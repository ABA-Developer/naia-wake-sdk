import ctypes as C
import os
import threading
from typing import List, NamedTuple, Union

from . import _native

_ERRORS = {
    -1: "invalid argument",
    -2: "sample rate must be 8000 to 192000 Hz",
    -3: "float samples must be -1 to 1; send PCM16 as bytes or int16",
}
# Struct code without the byte order mark -> sample size. Plain bytes are read as little-endian PCM16.
_FORMATS = {"b": 1, "B": 1, "c": 1, "h": 2, "f": 4}
_loading = threading.Lock()  # without this, threads that start together would each load the model


def _after_fork() -> None:
    """A lock that another thread holds during a fork is never released in the child process."""
    global _loading
    _loading = threading.Lock()


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_after_fork)


class NaiaWakeError(ValueError):
    """Audio or an option that the engine rejects."""


class Detection(NamedTuple):
    at: float
    """Position in the audio stream in seconds, counted from the first sample."""
    score: float
    """0 to 1."""


class Detector:
    """A detector for one mono audio stream.

    `sensitivity`: "normal", "high", or your own score threshold above 0 and up to 1.
    `cooldown`: minimum gap between detections, in seconds.
    """

    def __init__(self, sensitivity: Union[str, float] = "normal", cooldown: float = 1.5) -> None:
        self._pointer = None
        self._lock = threading.Lock()
        self._odd = b""
        modes = {"normal": 0, "high": 1}
        if isinstance(sensitivity, str) and sensitivity in modes:
            mode, threshold = modes[sensitivity], 0.0
        elif isinstance(sensitivity, (int, float)) and not isinstance(sensitivity, bool) and 0 < sensitivity <= 1:
            mode, threshold = 2, float(sensitivity)
        else:
            raise NaiaWakeError("sensitivity must be 'normal', 'high', or a number above 0 and up to 1")
        if not (isinstance(cooldown, (int, float)) and 0 <= cooldown <= 3600):
            raise NaiaWakeError("cooldown must be 0 to 3600 seconds")
        with _loading:
            self._lib, model = _native.library(), _native.model()
        self._pointer = self._lib.naia_detector_new(model, mode, threshold, round(cooldown * 1000))
        if not self._pointer:
            raise NaiaWakeError(_ERRORS[-1])

    def push(self, audio, sample_rate: int) -> List[Detection]:
        """Sends audio and returns the new detections.

        `audio` is little-endian PCM16 bytes, or a one-dimensional int16 or float32 array (`array.array`, NumPy, and
        similar).
        """
        # NumPy integers have __index__ too.
        if not (hasattr(sample_rate, "__index__") and 8000 <= sample_rate <= 192000):
            raise NaiaWakeError(_ERRORS[-2])
        view = memoryview(audio)
        size = _FORMATS.get(view.format.lstrip("@=<"))
        if size is None or view.ndim != 1:
            raise NaiaWakeError(
                f"audio must be PCM16 bytes, or a one-dimensional int16 or float32 array; "
                f"this is {view.format!r} with {view.ndim} dimension(s)"
            )
        data = view.tobytes()
        with self._lock:
            self._check_open()
            if size == 1:  # a pipe can cut a sample in half
                data = self._odd + data
                even = len(data) // 2 * 2
                self._odd, data = data[even:], data[:even]
                size = 2
            # A ctypes copy is always aligned; bytes are not guaranteed to be.
            samples = ((C.c_int16 if size == 2 else C.c_float) * (len(data) // size)).from_buffer_copy(data)
            push = self._lib.naia_detector_push_i16 if size == 2 else self._lib.naia_detector_push_f32
            code = push(self._pointer, samples, len(samples), int(sample_rate))
            if code < 0:
                raise NaiaWakeError(_ERRORS.get(code, f"internal engine error ({code})"))
            found = []
            hit = _native.CDetection()
            while self._lib.naia_detector_next(self._pointer, C.byref(hit)) == 1:
                found.append(Detection(hit.at_ms / 1000, hit.score))
            return found

    def take_peak(self) -> float:
        """The highest score since the last call, for meters and logs."""
        with self._lock:
            self._check_open()
            return self._lib.naia_detector_take_peak(self._pointer)

    def reset(self) -> None:
        """Starts over, for when the audio stream was interrupted."""
        with self._lock:
            self._check_open()
            self._lib.naia_detector_reset(self._pointer)
            self._odd = b""

    def close(self) -> None:
        """Frees the memory. Safe to call more than once."""
        with self._lock:
            if self._pointer:
                self._lib.naia_detector_free(self._pointer)
            self._pointer = None

    def _check_open(self) -> None:
        if not self._pointer:
            raise NaiaWakeError("the detector is closed")

    def __enter__(self) -> "Detector":
        return self

    def __exit__(self, *_) -> None:
        self.close()

    def __del__(self) -> None:
        # The lock can only be held here if the process was forked while another thread was in push. In the child, that
        # detector is in an unfinished state and its lock is never released, so its memory is left alone.
        if getattr(self, "_pointer", None) and self._lock.acquire(blocking=False):
            self._lib.naia_detector_free(self._pointer)
            self._pointer = None
            self._lock.release()
