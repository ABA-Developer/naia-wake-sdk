"""Detects the wake phrase "Hi/Halo NAIA" in an audio stream, without internet."""

from ._detector import Detection, Detector, NaiaWakeError

__all__ = ["Detection", "Detector", "NaiaWakeError"]
