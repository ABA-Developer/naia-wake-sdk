import array
import subprocess
import sys
import threading
import unittest
import wave
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from naia_wake import Detector, NaiaWakeError, _native

ROOT = Path(__file__).parents[3]
CLIPS = ROOT / "testdata/clips"


def read_clip(path):
    """PCM16 with 0.5 seconds of silence before it and 1.6 seconds after it, as from a microphone."""
    with wave.open(str(CLIPS / path)) as wav:
        rate = wav.getframerate()
        pcm = wav.readframes(wav.getnframes())
    return bytes(rate // 2 * 2) + pcm + bytes(int(rate * 1.6) * 2), rate


def detect(clip, size=3200, **config):
    pcm, rate = clip
    with Detector(**config) as detector:
        return [hit for at in range(0, len(pcm), size) for hit in detector.push(pcm[at : at + size], rate)]


WAKE = read_clip("wake/01_halo-naia_l1.wav")


class DetectorTest(unittest.TestCase):
    def test_each_clip_alone(self):
        files = [(f"{folder}/{p.name}", want) for folder, want in (("wake", 1), ("other", 0))
                 for p in (CLIPS / folder).iterdir()]
        self.assertEqual(len(files), 40)
        with ThreadPoolExecutor(4) as pool:  # also tests several detectors in different threads
            for (name, want), hits in zip(files, pool.map(lambda f: detect(read_clip(f[0])), files)):
                self.assertEqual(len(hits), want, name)
                for hit in hits:
                    self.assertTrue(0.7 < hit.score <= 1)

    def test_chunk_size_and_audio_type_do_not_matter(self):
        want = detect(WAKE)
        self.assertEqual(len(want), 1)
        for size in (1, 1021, 10**7):
            self.assertEqual(detect(WAKE, size), want)
        pcm, rate = WAKE
        ints = array.array("h", pcm)
        floats = array.array("f", (v / 32768 for v in ints))
        stereo = array.array("h", (v for sample in ints for v in (sample, 0)))
        views = (memoryview(pcm), memoryview(b"x" + pcm)[1:], memoryview(stereo)[::2])
        for audio in (bytearray(pcm), ints, floats, *views):
            self.assertEqual(Detector().push(audio, rate), want)

    def test_reset_peak_and_cooldown(self):
        pcm, rate = WAKE
        detector = Detector()
        first = detector.push(pcm, rate)
        self.assertGreater(detector.take_peak(), 0.7)
        self.assertEqual(detector.take_peak(), 0)
        detector.push(b"\0", rate)
        detector.reset()
        self.assertEqual(detector.push(pcm, rate), first)
        self.assertEqual(len(detect((pcm * 2, rate))), 2)
        self.assertEqual(len(detect((pcm * 2, rate), cooldown=60)), 1)

    def test_sensitivity(self):
        normal, high, low = (detect(WAKE, sensitivity=s)[0].at for s in ("normal", "high", 0.01))
        self.assertLessEqual(high, normal)
        self.assertLessEqual(low, high)

    def test_errors(self):
        for config in ({"sensitivity": "sensitive"}, {"sensitivity": 0}, {"sensitivity": 1.1}, {"sensitivity": None},
                       {"sensitivity": float("nan")}, {"cooldown": -1}, {"cooldown": float("inf")}):
            with self.assertRaises(NaiaWakeError, msg=config):
                Detector(**config)
        pcm, rate = WAKE
        detector = Detector()
        for wrong in ((pcm, 7999), (pcm, 192001), (pcm, 16000.0), (array.array("d", [0]), 16000),
                      (array.array("f", [300]), 16000), (memoryview(bytes(8)).cast("h", (2, 2)), 16000)):
            with self.assertRaises(NaiaWakeError):
                detector.push(*wrong)
        self.assertEqual(len(detector.push(pcm, rate)), 1)
        detector.close()
        detector.close()
        with self.assertRaises(NaiaWakeError):
            detector.push(pcm, rate)

    def test_threads_share_one_model(self):
        _native.model.cache_clear()
        with ThreadPoolExecutor(8) as pool:
            list(pool.map(lambda _: Detector(), range(8)))
        self.assertEqual(_native.model.cache_info().misses, 1)

    def test_close_waits_for_push_in_another_thread(self):
        pcm, rate = WAKE
        detector = Detector()
        started = threading.Event()

        def push_until_closed():
            with self.assertRaisesRegex(NaiaWakeError, "closed"):
                while True:
                    detector.push(pcm, rate)
                    started.set()

        with ThreadPoolExecutor(1) as pool:
            result = pool.submit(push_until_closed)
            started.wait(10)
            detector.close()
            result.result(10)

    def test_discarded_while_locked(self):
        # The state in a child process if the fork happens while another thread is in push.
        detector = Detector()
        detector._lock.acquire()
        thread = threading.Thread(target=detector.__del__, daemon=True)
        thread.start()
        thread.join(5)
        self.assertFalse(thread.is_alive())

    def test_fork_while_loading(self):
        code = (
            "import os, signal\n"
            "from naia_wake import Detector, _detector\n"
            "_detector._loading.acquire()\n"  # like another thread that is loading the model
            "if os.fork() == 0:\n"
            "    signal.alarm(20)\n"
            "    Detector().close()\n"
            "    os._exit(0)\n"
            "raise SystemExit(os.wait()[1])\n"
        )
        self.assertEqual(subprocess.run([sys.executable, "-c", code], timeout=60).returncode, 0)

    def test_interpreter_exits_quietly(self):
        code = (
            "import threading, time, naia_wake\n"
            "detector = naia_wake.Detector()\n"
            "def work():\n"
            "    while True: detector.push(bytes(32000), 16000)\n"
            "threading.Thread(target=work, daemon=True).start()\n"
            "time.sleep(0.1)\n"
        )
        done = subprocess.run([sys.executable, "-c", code], capture_output=True, timeout=60)
        self.assertEqual((done.returncode, done.stderr), (0, b""))

    def test_model_matches_the_repo(self):
        packaged = ROOT / "bindings/python/src/naia_wake/naia-wake.naia"
        self.assertEqual(packaged.read_bytes(), (ROOT / "models/naia-wake.naia").read_bytes())


if __name__ == "__main__":
    unittest.main()
