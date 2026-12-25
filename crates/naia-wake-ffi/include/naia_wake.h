/* NAIA Wake C ABI. The implementation is in src/lib.rs; change both together and raise naia_abi_version(). */
#ifndef NAIA_WAKE_H
#define NAIA_WAKE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct naia_model naia_model;
typedef struct naia_detector naia_detector;

typedef struct {
  uint64_t at_ms; /* position in the audio stream, from the first sample */
  float score;    /* 0 to 1 */
} naia_detection;

enum {
  NAIA_ERR_ARGUMENT = -1,             /* pointer is NULL or misaligned, or the size makes no sense */
  NAIA_ERR_SAMPLE_RATE = -2,          /* outside 8000 to 192000 Hz */
  NAIA_ERR_SAMPLES_OUT_OF_RANGE = -3, /* float above 8, while -1 to 1 is normal; use push_i16 for PCM16 */
  NAIA_ERR_INVALID_MODEL = -4,
  NAIA_ERR_MODEL_VERSION = -5,
  NAIA_ERR_INTERNAL = -99 /* bug in the SDK; the detector has started over, as after a reset */
};

enum { NAIA_SENSITIVITY_NORMAL = 0, NAIA_SENSITIVITY_HIGH = 1, NAIA_SENSITIVITY_THRESHOLD = 2 };

uint32_t naia_abi_version(void);

/* Memory for sending data to the WASM module. Native programs may use their own memory. */
uint8_t *naia_alloc(size_t len);
void naia_dealloc(uint8_t *p, size_t len);

/* `bytes` = contents of a .naia file; they may be freed once this returns. NULL on failure, with the code in *error.
   Many detectors and threads may share one model. Detectors stay alive after their model is freed. */
naia_model *naia_model_new(const uint8_t *bytes, size_t len, int32_t *error);
void naia_model_free(naia_model *model);

/* One detector per audio stream, used by only one thread at a time. NULL if an argument is wrong.
   `threshold` is only used with NAIA_SENSITIVITY_THRESHOLD: 0 to 1, then clamped to 0.01 to 0.99. */
naia_detector *naia_detector_new(const naia_model *model, int32_t sensitivity, float threshold, uint32_t cooldown_ms);
void naia_detector_free(naia_detector *d);

/* Mono audio. Returns the number of detections waiting to be taken, or a negative error code. */
int32_t naia_detector_push_i16(naia_detector *d, const int16_t *samples, size_t n, uint32_t sample_rate);
int32_t naia_detector_push_f32(naia_detector *d, const float *samples, size_t n, uint32_t sample_rate);

/* 1 if `out` was filled, 0 if there are no more, NAIA_ERR_ARGUMENT if a pointer is NULL. Repeat while it returns 1. */
int32_t naia_detector_next(naia_detector *d, naia_detection *out);

/* Highest score since the last call. */
float naia_detector_take_peak(naia_detector *d);

/* Starts over, for an audio stream that was interrupted. */
void naia_detector_reset(naia_detector *d);

#ifdef __cplusplus
}
#endif

#endif
