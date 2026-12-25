// A copy of crates/naia-wake-ffi/include/naia_wake.h.
// ignore_for_file: public_member_api_docs
import 'dart:ffi';

final class NaiaModel extends Opaque {}

final class NaiaDetector extends Opaque {}

final class NaiaDetection extends Struct {
  @Uint64()
  external int atMs;

  @Float()
  external double score;
}

@Native<Uint32 Function()>(symbol: 'naia_abi_version')
external int abiVersion();

@Native<Pointer<NaiaModel> Function(Pointer<Uint8>, Size, Pointer<Int32>)>(
  symbol: 'naia_model_new',
)
external Pointer<NaiaModel> modelNew(
  Pointer<Uint8> bytes,
  int length,
  Pointer<Int32> error,
);

@Native<Void Function(Pointer<NaiaModel>)>(symbol: 'naia_model_free')
external void modelFree(Pointer<NaiaModel> model);

@Native<
  Pointer<NaiaDetector> Function(Pointer<NaiaModel>, Int32, Float, Uint32)
>(symbol: 'naia_detector_new')
external Pointer<NaiaDetector> detectorNew(
  Pointer<NaiaModel> model,
  int sensitivity,
  double threshold,
  int cooldownMs,
);

@Native<Void Function(Pointer<NaiaDetector>)>(symbol: 'naia_detector_free')
external void detectorFree(Pointer<NaiaDetector> detector);

@Native<Int32 Function(Pointer<NaiaDetector>, Pointer<Int16>, Size, Uint32)>(
  symbol: 'naia_detector_push_i16',
)
external int detectorPushI16(
  Pointer<NaiaDetector> detector,
  Pointer<Int16> samples,
  int count,
  int sampleRate,
);

@Native<Int32 Function(Pointer<NaiaDetector>, Pointer<NaiaDetection>)>(
  symbol: 'naia_detector_next',
)
external int detectorNext(
  Pointer<NaiaDetector> detector,
  Pointer<NaiaDetection> out,
);

@Native<Void Function(Pointer<NaiaDetector>)>(symbol: 'naia_detector_reset')
external void detectorReset(Pointer<NaiaDetector> detector);
