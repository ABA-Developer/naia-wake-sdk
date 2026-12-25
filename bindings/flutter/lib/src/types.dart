import 'package:flutter/foundation.dart';

/// One detected wake phrase.
class WakeDetection {
  /// Created by this package; apps receive it from `NaiaWake.detections`.
  const WakeDetection({required this.at, required this.score});

  /// Position in the audio stream, counted from the first sample or from the
  /// last `reset`.
  final Duration at;

  /// Confidence, 0 to 1.
  final double score;

  @override
  String toString() => 'WakeDetection(at: $at, score: $score)';
}

/// How easily a wake phrase is accepted.
class WakeSensitivity {
  /// Your own score threshold, 0 to 1 (clamped to 0.01 to 0.99). The lower it
  /// is, the more easily it triggers.
  const WakeSensitivity.threshold(double this.threshold) : level = 2;

  const WakeSensitivity._(this.level) : threshold = null;

  /// The default.
  static const normal = WakeSensitivity._(0);

  /// Triggers more easily, with more false wakes.
  static const high = WakeSensitivity._(1);

  /// The `NAIA_SENSITIVITY_*` value in the C ABI.
  @internal
  final int level;

  /// Set only for [WakeSensitivity.threshold].
  @internal
  final double? threshold;
}

/// The cause of a [NaiaWakeException].
///
/// Minor versions may add values, so include a default case in every
/// `switch`.
enum NaiaWakeError {
  /// The model file is corrupt or is not a NAIA Wake model.
  invalidModel,

  /// The model was made for a different SDK version.
  unsupportedModelVersion,

  /// The sample rate is outside 8,000 to 192,000 Hz.
  unsupportedSampleRate,

  /// An error inside this package.
  internal,
}

/// An error from `NaiaWake.start` or `NaiaWake.detections`.
class NaiaWakeException implements Exception {
  /// Created by this package.
  const NaiaWakeException(this.error, this.message);

  /// The cause, for your code to check.
  final NaiaWakeError error;

  /// An explanation for developers.
  final String message;

  @override
  String toString() => 'NaiaWakeException(${error.name}): $message';
}
