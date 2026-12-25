package naiawake

import (
	"encoding/binary"
	"fmt"
	"math"
	"time"

	"github.com/tetratelabs/wazero/api"
)

// Detector detects the wake phrase in one mono audio stream. It may be used from any goroutine, but send the audio in
// order: concurrent calls to Push are safe, but the order of their audio is then undefined.
type Detector struct {
	in  *instance
	ptr uint32 // 0 once closed; guarded by in.mu
}

// Push takes 16-bit mono PCM of any length and returns the new detections. It does not keep pcm.
//
// Keep sending for as long as the stream is live, including during silence. If the audio stops, for example because a
// participant mutes the microphone, send one second of silence (zeros). Otherwise a wake phrase that was just spoken is
// held back until more audio arrives.
//
// If a client chooses sampleRate, allow only common rates such as 8,000, 16,000, 44,100, and 48,000: a rate like
// 191,999 Hz takes 10 MB per detector and makes the first Push slow.
func (d *Detector) Push(pcm []int16, sampleRate int) ([]Detection, error) {
	return push(d, format[int16]{d.in.pushI16, 2, encodeInt16}, pcm, sampleRate)
}

// PushFloat32 is the same as [Detector.Push], for float audio from -1 to 1.
func (d *Detector) PushFloat32(samples []float32, sampleRate int) ([]Detection, error) {
	// Checked in full up front, so that bad audio is never partly processed.
	for _, v := range samples {
		if v > maxAmplitude || v < -maxAmplitude {
			return nil, ErrSamplesOutOfRange
		}
	}
	return push(d, format[float32]{d.in.pushF32, 4, encodeFloat32}, samples, sampleRate)
}

// TakePeak returns the highest score (0 to 1) since the last call, for meters and logs. It returns 0 once the detector
// is closed.
func (d *Detector) TakePeak() float32 {
	d.in.mu.Lock()
	defer d.in.mu.Unlock()
	if d.ptr == 0 {
		return 0
	}
	peak, err := d.in.call(d.in.takePeak, uint64(d.ptr))
	if err != nil {
		return 0
	}
	return api.DecodeF32(peak)
}

// Reset starts over, like a new detector. Use it when the audio stream was interrupted.
func (d *Detector) Reset() {
	d.in.mu.Lock()
	defer d.in.mu.Unlock()
	if d.ptr != 0 {
		_, _ = d.in.call(d.in.reset, uint64(d.ptr)) // the next Push reports the error
	}
}

// Close releases the detector. It may be called more than once, also after [Engine.Close].
func (d *Detector) Close() error {
	d.in.mu.Lock()
	defer d.in.mu.Unlock()
	if d.ptr == 0 {
		return nil
	}
	ptr := d.ptr
	d.ptr = 0
	d.in.detectors.Add(-1)
	if d.in.err != nil {
		return nil // its memory was released with the instance
	}
	_, err := d.in.call(d.in.detectorFree, uint64(ptr))
	return err
}

// format pairs a sample type with the WASM function that accepts it.
type format[T any] struct {
	push   api.Function
	size   int // bytes per sample
	encode func(out []byte, samples []T)
}

func encodeInt16(out []byte, samples []int16) {
	for i, v := range samples {
		binary.LittleEndian.PutUint16(out[i*2:], uint16(v))
	}
}

func encodeFloat32(out []byte, samples []float32) {
	for i, v := range samples {
		binary.LittleEndian.PutUint32(out[i*4:], math.Float32bits(v))
	}
}

// push sends the audio in chunks of 1/chunksPerSecond seconds.
func push[T any](d *Detector, f format[T], samples []T, rate int) ([]Detection, error) {
	if rate <= 0 || rate > maxSampleRate {
		return nil, fmt.Errorf("%w, not %d", ErrSampleRate, rate)
	}
	var hits []Detection
	chunk := max(rate/chunksPerSecond, 1)
	for {
		n := min(len(samples), chunk)
		found, err := pushChunk(d, f, samples[:n], rate)
		hits = append(hits, found...)
		if err != nil {
			return hits, err
		}
		if samples = samples[n:]; len(samples) == 0 {
			return hits, nil
		}
	}
}

func pushChunk[T any](d *Detector, f format[T], samples []T, rate int) ([]Detection, error) {
	in := d.in
	in.mu.Lock()
	defer in.mu.Unlock()
	if d.ptr == 0 {
		return nil, ErrClosed
	}
	if in.err != nil {
		return nil, in.err
	}
	// Fetched again every time, because WASM memory can move when it grows.
	out, _ := in.module.Memory().Read(in.input, uint32(len(samples)*f.size))
	f.encode(out, samples)
	result, err := in.call(f.push, uint64(d.ptr), uint64(in.input), uint64(len(samples)), uint64(rate))
	if err != nil {
		return nil, err
	}
	pending := api.DecodeI32(result)
	switch {
	case pending == codeSampleRate:
		return nil, fmt.Errorf("%w, not %d", ErrSampleRate, rate)
	case pending == codeSamplesRange:
		return nil, ErrSamplesOutOfRange
	case pending < 0:
		return nil, fmt.Errorf("%w: code %d", ErrInternal, pending)
	}
	var hits []Detection
	for range pending {
		if _, err := in.call(in.next, uint64(d.ptr), uint64(in.output)); err != nil {
			return hits, err
		}
		ms, _ := in.module.Memory().ReadUint64Le(in.output)
		score, _ := in.module.Memory().ReadFloat32Le(in.output + 8)
		hits = append(hits, Detection{At: time.Duration(ms) * time.Millisecond, Score: score})
	}
	return hits, nil
}
