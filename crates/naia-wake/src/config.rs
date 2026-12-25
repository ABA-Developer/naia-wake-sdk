//! Settings that SDK users can choose.
use std::time::Duration;

/// How easily a wake phrase is accepted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Sensitivity {
    /// The default. Use this for servers and meetings.
    #[default]
    Normal,
    /// Triggers more easily, with more false wakes.
    High,
    /// Your own score threshold, 0 to 1. The value is clamped to 0.01 to 0.99, and NaN counts as 0.5.
    Threshold(f32),
}

/// Settings for a [`Detector`](crate::Detector).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Config {
    /// How easily a wake phrase is accepted.
    pub sensitivity: Sensitivity,
    /// Minimum time between detections, so that one wake phrase is not counted twice. The default is 1.5 seconds.
    pub cooldown: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self { sensitivity: Sensitivity::Normal, cooldown: Duration::from_millis(1500) }
    }
}

impl Config {
    /// Changes the sensitivity.
    #[must_use]
    pub fn with_sensitivity(mut self, sensitivity: Sensitivity) -> Self {
        self.sensitivity = sensitivity;
        self
    }

    /// Changes the minimum time between detections.
    #[must_use]
    pub fn with_cooldown(mut self, cooldown: Duration) -> Self {
        self.cooldown = cooldown;
        self
    }
}
