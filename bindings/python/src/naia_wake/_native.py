"""Loads the native library and the model. The C header is crates/naia-wake-ffi/include/naia_wake.h."""

import ctypes as C
import platform
import sys
from functools import lru_cache
from pathlib import Path

HERE = Path(__file__).parent
ARCHITECTURES = {
    "x86_64": "x64",
    "aarch64": "arm64",
    "arm64": "arm64",
    "armv7l": "armv7",
    "armv8l": "armv7",  # 32-bit Python on a 64-bit kernel, for example in a container
}
PLATFORMS = ("linux-x64", "linux-arm64", "linux-armv7", "macos-x64", "macos-arm64")


class CDetection(C.Structure):
    _fields_ = [("at_ms", C.c_uint64), ("score", C.c_float)]


def platform_name() -> str:
    system = {"linux": "linux", "darwin": "macos"}.get(sys.platform, sys.platform)
    machine = platform.machine().lower()
    # A 64-bit OS can run a 32-bit Python, for example on old Raspberry Pi OS.
    if machine == "aarch64" and sys.maxsize < 2**32:
        machine = "armv7l"
    return f"{system}-{ARCHITECTURES.get(machine, machine)}"


@lru_cache(maxsize=None)
def library() -> C.CDLL:
    name = platform_name()
    if name not in PLATFORMS:
        raise ImportError(f"naia-wake does not support {name}. Supported platforms: {', '.join(PLATFORMS)}")
    suffix = "dylib" if name.startswith("macos") else "so"
    try:
        lib = C.CDLL(str(HERE / "lib" / name / f"libnaia_wake.{suffix}"))
    except OSError as error:
        raise ImportError(f"could not load the naia-wake library for {name}: {error}") from error

    pointer, size, i32, u32 = C.c_void_p, C.c_size_t, C.c_int32, C.c_uint32
    for function, result, arguments in (
        ("naia_model_new", pointer, [C.c_char_p, size, C.POINTER(i32)]),
        ("naia_detector_new", pointer, [pointer, i32, C.c_float, u32]),
        ("naia_detector_free", None, [pointer]),
        ("naia_detector_push_i16", i32, [pointer, pointer, size, u32]),
        ("naia_detector_push_f32", i32, [pointer, pointer, size, u32]),
        ("naia_detector_next", i32, [pointer, C.POINTER(CDetection)]),
        ("naia_detector_take_peak", C.c_float, [pointer]),
        ("naia_detector_reset", None, [pointer]),
    ):
        entry = getattr(lib, function)
        entry.restype, entry.argtypes = result, arguments
    return lib


@lru_cache(maxsize=None)
def model() -> int:
    """One model for the whole process; it is never freed."""
    data = (HERE / "naia-wake.naia").read_bytes()
    code = C.c_int32()
    loaded = library().naia_model_new(data, len(data), C.byref(code))
    if not loaded:
        raise ImportError(f"could not load the naia-wake model (code {code.value}); reinstall the package")
    return loaded
