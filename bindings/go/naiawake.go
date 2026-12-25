// Package naiawake detects the wake phrases "Hi NAIA" and "Halo NAIA" in an audio stream, fully offline.
//
// Create one [Engine] per process, then one [Detector] for each audio stream (for example, each meeting participant).
// The package does not use cgo, and the model is included.
//
// For realtime audio, use amd64 or arm64. On other architectures, including 32-bit ARM, the engine runs in an
// interpreter that is hundreds of times slower, so it cannot keep up with an audio stream.
package naiawake

import (
	"context"
	"errors"
	"fmt"
	"math"
	"runtime"
	"sync"
	"time"

	"github.com/tetratelabs/wazero"
)

// Errors returned by this package. Check them with [errors.Is].
var (
	// ErrSampleRate means the sample rate is outside 8,000 to 192,000 Hz.
	ErrSampleRate = errors.New("naiawake: sample rate must be 8000 to 192000 Hz")
	// ErrSamplesOutOfRange means audio values are far outside -1 to 1 (beyond 8). Usually this is PCM16 that was not
	// divided by 32768; use [Detector.Push] for PCM16.
	ErrSamplesOutOfRange = errors.New("naiawake: audio values are far outside -1 to 1 (use Push for PCM16)")
	// ErrConfig means a value in [Config] or [Options] is invalid.
	ErrConfig = errors.New("naiawake: invalid configuration")
	// ErrClosed means the detector or its engine is closed.
	ErrClosed = errors.New("naiawake: already closed")
	// ErrInternal wraps an engine failure. The detector that returned it can no longer be used; close it and create a
	// new one from the same [Engine].
	ErrInternal = errors.New("naiawake: engine failure")
)

// Sensitivity is how easily a wake phrase is accepted.
type Sensitivity int

const (
	// Normal is the default, for servers and meetings.
	Normal Sensitivity = iota
	// High triggers more easily, with more false wakes.
	High
)

// Config configures one [Detector]. Zero values mean the defaults.
type Config struct {
	Sensitivity Sensitivity
	// Threshold is your own score threshold, above 0 and up to 1, clamped to 0.01 to 0.99. If set, Sensitivity is
	// ignored.
	Threshold float32
	// Cooldown is the minimum gap between detections, so that one wake phrase is not counted twice. The default is 1.5
	// seconds.
	Cooldown time.Duration
}

// Options configures the [Engine]. Zero values mean the defaults.
type Options struct {
	// Workers is the maximum number of streams processed in parallel. The default is the number of CPUs
	// (runtime.GOMAXPROCS), up to 4. Each worker takes about 21 MB and is created only as detectors are added. The
	// number of detectors is not limited; raise Workers if you serve more than about 30 streams at once.
	Workers int
	// CacheDir stores the compiled engine, which brings [New] down from about 75 MB and 0.2 seconds to 35 MB and 0.05
	// seconds. Optional. The user that runs the service must be able to write to the folder (on distroless nonroot, a
	// new volume belongs to root). Its contents are executed as code, so do not use a folder that other users can write
	// to.
	CacheDir string
}

// Detection is one detected wake phrase.
type Detection struct {
	At    time.Duration // position in the audio stream, counted from the first sample
	Score float32       // confidence of the model, 0 to 1
}

// Engine holds the model and the engine. It is safe for use by multiple goroutines.
//
// One stream uses about 50 ms of CPU per second of audio, and possibly several times that on a slow or busy CPU. Plan
// for 7 to 10 streams per core. If there is not enough CPU, [Detector.Push] slows down and audio piles up in your app,
// so limit the length of your audio queue.
type Engine struct {
	runtime wazero.Runtime
	module  wazero.CompiledModule
	cache   wazero.CompilationCache // nil without CacheDir
	workers int

	mu        sync.Mutex
	instances []*instance
	closed    bool
}

// wazero 1.12 writes its version to a global variable without a lock when it creates a runtime or a cache, so two
// concurrent calls to New would race.
var wazeroInit sync.Mutex

// New prepares the engine. Once per process is enough, because compiling takes time and memory; see [Options].
func New(ctx context.Context, opts Options) (*Engine, error) {
	if opts.Workers < 0 {
		return nil, fmt.Errorf("%w: Workers %d", ErrConfig, opts.Workers)
	}
	e := &Engine{workers: opts.Workers}
	if e.workers == 0 {
		e.workers = min(runtime.GOMAXPROCS(0), defaultMaxWorkers)
	}
	err := e.start(ctx, opts.CacheDir)
	if errors.Is(err, ErrInternal) && opts.CacheDir != "" {
		// The cache file can be corrupt, for example after a power cut during a write.
		err = e.start(ctx, "")
	}
	if err != nil {
		return nil, err
	}
	return e, nil
}

// start compiles the engine and creates the first instance. If it fails, it leaves nothing behind.
func (e *Engine) start(ctx context.Context, cacheDir string) error {
	if err := e.newRuntime(ctx, cacheDir); err != nil {
		return err
	}
	var err error
	if e.module, err = e.runtime.CompileModule(ctx, wasmBytes); err != nil {
		err = fmt.Errorf("%w: %w", ErrInternal, err)
	} else {
		_, err = e.addInstance(ctx)
	}
	if err != nil {
		return errors.Join(err, e.release(ctx))
	}
	return nil
}

func (e *Engine) newRuntime(ctx context.Context, cacheDir string) error {
	wazeroInit.Lock()
	defer wazeroInit.Unlock()
	config := wazero.NewRuntimeConfig().WithDebugInfoEnabled(false)
	if cacheDir != "" {
		cache, err := wazero.NewCompilationCacheWithDir(cacheDir)
		if err != nil {
			return fmt.Errorf("%w: CacheDir: %w", ErrConfig, err)
		}
		e.cache = cache
		config = config.WithCompilationCache(cache)
	}
	e.runtime = wazero.NewRuntimeWithConfig(ctx, config)
	return nil
}

// NewDetector creates a detector for one audio stream. Call [Detector.Close] when the stream ends; a detector that is
// never closed holds about 0.5 MB until [Engine.Close].
func (e *Engine) NewDetector(config Config) (*Detector, error) {
	sensitivity, threshold := int32(config.Sensitivity), config.Threshold
	if threshold != 0 {
		sensitivity = sensitivityThreshold
	} else if config.Sensitivity != Normal && config.Sensitivity != High {
		return nil, fmt.Errorf("%w: Sensitivity %d", ErrConfig, config.Sensitivity)
	}
	if !(threshold >= 0 && threshold <= 1) { // also rejects NaN
		return nil, fmt.Errorf("%w: Threshold %v", ErrConfig, threshold)
	}
	cooldown := config.Cooldown
	if cooldown == 0 {
		cooldown = 1500 * time.Millisecond
	}
	if cooldown < 0 || cooldown.Milliseconds() > math.MaxUint32 {
		return nil, fmt.Errorf("%w: Cooldown %v", ErrConfig, cooldown)
	}

	e.mu.Lock()
	defer e.mu.Unlock()
	if e.closed {
		return nil, ErrClosed
	}
	in, err := e.pick()
	if err != nil {
		return nil, err
	}
	return in.newDetector(sensitivity, threshold, uint32(cooldown.Milliseconds()))
}

// pick returns the instance with the fewest detectors, or creates a new one if none is idle and there are fewer than
// Workers. Detectors in the same instance take turns on one core, so filling an instance first would delay detections
// while other cores are idle. The caller holds e.mu.
func (e *Engine) pick() (*instance, error) {
	var best *instance
	healthy := e.instances[:0]
	for _, in := range e.instances {
		if in.broken.Load() {
			continue
		}
		healthy = append(healthy, in)
		if best == nil || in.detectors.Load() < best.detectors.Load() {
			best = in
		}
	}
	clear(e.instances[len(healthy):])
	e.instances = healthy
	if best == nil || (best.detectors.Load() > 0 && len(e.instances) < e.workers) {
		return e.addInstance(context.Background())
	}
	return best, nil
}

func (e *Engine) addInstance(ctx context.Context) (*instance, error) {
	in, err := newInstance(ctx, e.runtime, e.module)
	if err != nil {
		return nil, err
	}
	e.instances = append(e.instances, in)
	return in, nil
}

// Close closes the engine and all its detectors. It waits briefly for calls in progress; after that, the detectors
// return [ErrClosed].
func (e *Engine) Close(ctx context.Context) error {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.closed {
		return nil
	}
	e.closed = true
	for _, in := range e.instances {
		in.mu.Lock()
		in.fail(ErrClosed)
		in.mu.Unlock()
	}
	e.instances = nil
	return e.release(ctx)
}

func (e *Engine) release(ctx context.Context) error {
	err := e.runtime.Close(ctx)
	if e.cache != nil {
		err = errors.Join(err, e.cache.Close(ctx))
		e.cache = nil
	}
	return err
}
