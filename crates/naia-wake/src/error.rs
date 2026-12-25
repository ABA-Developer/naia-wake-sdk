//! Errors the SDK can return.
use std::fmt;

/// An error from the SDK.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// The model file is damaged, truncated, or not a NAIA Wake model.
    InvalidModel(&'static str),
    /// The model was made for a format version that this SDK does not know.
    UnsupportedModelVersion(u32),
    /// The sample rate is outside 8,000 to 192,000 Hz.
    UnsupportedSampleRate(u32),
    /// Audio values far outside -1 to 1 (above 8). Usually PCM16 that was not divided by 32768; use
    /// [`Detector::push_i16`](crate::Detector::push_i16) for PCM16.
    SamplesOutOfRange,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidModel(why) => write!(f, "invalid model: {why}"),
            Self::UnsupportedModelVersion(v) => write!(f, "unsupported model format version: {v}"),
            Self::UnsupportedSampleRate(hz) => {
                write!(f, "unsupported sample rate: {hz} Hz (must be 8000 to 192000)")
            }
            Self::SamplesOutOfRange => {
                write!(f, "audio values far outside -1 to 1 (use push_i16 for PCM16)")
            }
        }
    }
}

impl std::error::Error for Error {}
