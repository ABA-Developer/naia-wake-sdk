package naiawake

import (
	"context"
	_ "embed"
	"fmt"
	"sync"
	"sync/atomic"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
)

// Created by scripts/build-go.sh.
var (
	//go:embed naia_wake.wasm
	wasmBytes []byte
	//go:embed naia-wake.naia
	modelBytes []byte
)

// Must match crates/naia-wake-ffi/include/naia_wake.h.
const (
	abiVersion           = 1
	codeSampleRate       = -2
	codeSamplesRange     = -3
	sensitivityThreshold = 2
	detectionSize        = 16
	maxSampleRate        = 192_000
	maxAmplitude         = 8 // MAX_AMPLITUDE in crates/naia-wake/src/detector.rs
)

const (
	// Each call sends at most 100 ms of audio. A goroutine cannot be preempted while WASM code runs, so a long call
	// holds up the garbage collector of the whole process, and also the other detectors in the same instance. With
	// chunks of this size, one call takes at most one model step.
	chunksPerSecond = 10
	inputSamples    = maxSampleRate / chunksPerSecond
	inputBytes      = inputSamples * 4

	reservedBytes = 20 << 20 // the model and about 8 detectors

	// A meeting with 20 participants runs as smoothly with 4 instances as with 8, but peaks at 144 MB, not 228 MB.
	defaultMaxWorkers = 4
)

// instance is one copy of the engine with its own memory. Everything that touches that memory holds mu.
type instance struct {
	detectors atomic.Int32
	broken    atomic.Bool

	mu     sync.Mutex
	err    error // if set, the instance can no longer be used
	module api.Module
	model  uint32
	input  uint32 // shared by all detectors, one at a time
	output uint32 // one naia_detection
	stack  [5]uint64

	detectorNew, detectorFree, pushI16, pushF32, next, takePeak, reset api.Function
}

func newInstance(ctx context.Context, rt wazero.Runtime, compiled wazero.CompiledModule) (*instance, error) {
	module, err := rt.InstantiateModule(ctx, compiled, wazero.NewModuleConfig().WithName(""))
	if err != nil {
		return nil, fmt.Errorf("%w: %w", ErrInternal, err)
	}
	in := &instance{
		module:       module,
		detectorNew:  module.ExportedFunction("naia_detector_new"),
		detectorFree: module.ExportedFunction("naia_detector_free"),
		pushI16:      module.ExportedFunction("naia_detector_push_i16"),
		pushF32:      module.ExportedFunction("naia_detector_push_f32"),
		next:         module.ExportedFunction("naia_detector_next"),
		takePeak:     module.ExportedFunction("naia_detector_take_peak"),
		reset:        module.ExportedFunction("naia_detector_reset"),
	}
	if err := in.load(); err != nil {
		in.fail(err)
		return nil, in.err
	}
	return in, nil
}

func (in *instance) load() error {
	version, err := in.call(in.module.ExportedFunction("naia_abi_version"))
	if err != nil {
		return err
	}
	if version != abiVersion {
		return fmt.Errorf("%w: ABI version %d, want %d", ErrInternal, version, abiVersion)
	}
	alloc := in.module.ExportedFunction("naia_alloc")
	dealloc := in.module.ExportedFunction("naia_dealloc")
	// When WASM memory grows bit by bit, Go copies all of it again and again. Reserve it in one go, then give it back
	// to the allocator inside WASM.
	reserved, err := in.call(alloc, reservedBytes)
	if err != nil {
		return err
	}
	if _, err := in.call(dealloc, reserved, reservedBytes); err != nil {
		return err
	}
	size := uint64(len(modelBytes))
	bytes, err := in.call(alloc, size)
	if err != nil {
		return err
	}
	if !in.module.Memory().Write(uint32(bytes), modelBytes) {
		return fmt.Errorf("%w: not enough memory for the model", ErrInternal)
	}
	model, err := in.call(in.module.ExportedFunction("naia_model_new"), bytes, size, 0)
	if err != nil {
		return err
	}
	if model == 0 {
		return fmt.Errorf("%w: invalid model", ErrInternal)
	}
	if _, err := in.call(dealloc, bytes, size); err != nil {
		return err
	}
	buffer, err := in.call(alloc, inputBytes+detectionSize)
	if err != nil {
		return err
	}
	if buffer == 0 {
		return fmt.Errorf("%w: not enough memory for audio", ErrInternal)
	}
	in.model, in.input, in.output = uint32(model), uint32(buffer), uint32(buffer)+inputBytes
	return nil
}

// call runs one WASM function. After a trap the memory can no longer be trusted, so the instance is discarded.
func (in *instance) call(f api.Function, args ...uint64) (uint64, error) {
	if in.err != nil {
		return 0, in.err
	}
	copy(in.stack[:], args)
	if err := f.CallWithStack(context.Background(), in.stack[:]); err != nil {
		in.fail(fmt.Errorf("%w: %w", ErrInternal, err))
		return 0, in.err
	}
	return in.stack[0], nil
}

// fail marks the instance as broken or closed, and releases its memory.
func (in *instance) fail(err error) {
	if in.err == nil {
		in.err = err
		in.broken.Store(true)
		_ = in.module.Close(context.Background())
	}
}

func (in *instance) newDetector(sensitivity int32, threshold float32, cooldownMS uint32) (*Detector, error) {
	in.mu.Lock()
	defer in.mu.Unlock()
	ptr, err := in.call(in.detectorNew,
		uint64(in.model), api.EncodeI32(sensitivity), api.EncodeF32(threshold), uint64(cooldownMS))
	if err != nil {
		return nil, err
	}
	if ptr == 0 {
		return nil, fmt.Errorf("%w: could not create the detector", ErrInternal)
	}
	in.detectors.Add(1)
	return &Detector{in: in, ptr: uint32(ptr)}, nil
}
