package naiawake

import (
	"bytes"
	"cmp"
	"context"
	"encoding/binary"
	"errors"
	"math"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// The engine is compiled once for all tests, because compiling with -race takes more than ten seconds of CPU.
var sharedCache string

func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "naiawake")
	if err != nil {
		panic(err)
	}
	e, err := New(context.Background(), Options{CacheDir: dir})
	if err != nil {
		panic(err)
	}
	e.Close(context.Background())
	sharedCache = dir
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

type clip struct {
	name string
	rate int
	pcm  []int16 // clip + 1.6 seconds of silence
	hits int
}

// readWAV reads a mono PCM16 WAV file.
func readWAV(path string) (pcm []int16, rate int, err error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return nil, 0, err
	}
	if len(b) < 12 || string(b[:4]) != "RIFF" || string(b[8:12]) != "WAVE" {
		return nil, 0, errors.New("not a WAV file")
	}
	for b = b[12:]; len(b) >= 8; {
		id, size := string(b[:4]), int(binary.LittleEndian.Uint32(b[4:]))
		body := b[8:min(8+size, len(b))]
		switch id {
		case "fmt ":
			u16 := func(at int) uint16 { return binary.LittleEndian.Uint16(body[at:]) }
			if format, channels, bits := u16(0), u16(2), u16(14); format != 1 || channels != 1 || bits != 16 {
				return nil, 0, errors.New("not mono PCM16")
			}
			rate = int(binary.LittleEndian.Uint32(body[4:]))
		case "data":
			pcm = make([]int16, len(body)/2)
			for i := range pcm {
				pcm[i] = int16(binary.LittleEndian.Uint16(body[i*2:]))
			}
			return pcm, rate, nil
		}
		b = b[min(8+size+size%2, len(b)):]
	}
	return nil, 0, errors.New("no data")
}

// clips loads the 40 clips, sorted by voice, then number. Those in wake must trigger once; those in other must not.
var clips = sync.OnceValues(func() ([]clip, error) {
	paths, err := filepath.Glob("../../testdata/clips/*/*.wav")
	if err != nil {
		return nil, err
	}
	var all []clip
	for _, path := range paths {
		pcm, rate, err := readWAV(path)
		if err != nil {
			return nil, err
		}
		c := clip{name: strings.TrimSuffix(filepath.Base(path), ".wav"), rate: rate}
		c.pcm = append(pcm, make([]int16, rate*8/5)...)
		if filepath.Base(filepath.Dir(path)) == "wake" {
			c.hits = 1
		}
		all = append(all, c)
	}
	voice := func(c clip) string { return c.name[strings.LastIndex(c.name, "_"):] }
	slices.SortFunc(all, func(a, b clip) int {
		return cmp.Or(strings.Compare(voice(a), voice(b)), strings.Compare(a.name, b.name))
	})
	return all, nil
})

func loadClips(tb testing.TB) []clip {
	tb.Helper()
	all, err := clips()
	if err != nil {
		tb.Fatal(err)
	}
	if len(all) != 40 {
		tb.Fatalf("%d clips, want 40", len(all))
	}
	return all
}

// stream joins all clips as if they came from one microphone, after half a second of silence.
func stream(tb testing.TB) ([]int16, int) {
	tb.Helper()
	all := loadClips(tb)
	rate := all[0].rate
	pcm := make([]int16, rate/2)
	for _, c := range all {
		if c.rate != rate {
			tb.Fatalf("%s: rate %d, want %d", c.name, c.rate, rate)
		}
		pcm = append(pcm, c.pcm...)
	}
	return pcm, rate
}

func newEngine(tb testing.TB, opts Options) *Engine {
	tb.Helper()
	if opts.CacheDir == "" {
		opts.CacheDir = sharedCache
	}
	e, err := New(context.Background(), opts)
	if err != nil {
		tb.Fatal(err)
	}
	tb.Cleanup(func() {
		if err := e.Close(context.Background()); err != nil {
			tb.Error(err)
		}
	})
	return e
}

func newDetector(tb testing.TB, e *Engine) *Detector {
	tb.Helper()
	d, err := e.NewDetector(Config{})
	if err != nil {
		tb.Fatal(err)
	}
	tb.Cleanup(func() { d.Close() })
	return d
}

func pushChunks(tb testing.TB, d *Detector, pcm []int16, rate, size int) []Detection {
	tb.Helper()
	var hits []Detection
	for c := range slices.Chunk(pcm, size) {
		h, err := d.Push(c, rate)
		if err != nil {
			tb.Error(err) // not Fatal: also called from other goroutines
			return hits
		}
		hits = append(hits, h...)
	}
	return hits
}

func toFloat(pcm []int16) []float32 {
	out := make([]float32, len(pcm))
	for i, v := range pcm {
		out[i] = float32(v) / 32768
	}
	return out
}

func TestEmbeddedModelIsCurrent(t *testing.T) {
	want, err := os.ReadFile("../../models/naia-wake.naia")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(modelBytes, want) {
		t.Fatal("the model copy differs from models/naia-wake.naia; run scripts/build-go.sh")
	}
}

func TestEachClipAlone(t *testing.T) {
	t.Parallel()
	for _, c := range loadClips(t) {
		t.Run(c.name, func(t *testing.T) {
			t.Parallel()
			d := newDetector(t, newEngine(t, Options{Workers: 1}))
			pushChunks(t, d, make([]int16, c.rate/2), c.rate, c.rate)
			if hits := pushChunks(t, d, c.pcm, c.rate, 512); len(hits) != c.hits {
				t.Fatalf("%d detections, want %d: %v", len(hits), c.hits, hits)
			}
		})
	}
}

// Every wake phrase must be detected in its own clip, and the results must not depend on the chunk size.
func TestOneStreamAnyChunkSize(t *testing.T) {
	t.Parallel()
	pcm, rate := stream(t)

	sizes := []int{rate / 10, len(pcm)}
	got := make([][]Detection, len(sizes))
	var wg sync.WaitGroup
	for i, size := range sizes {
		d := newDetector(t, newEngine(t, Options{Workers: 1}))
		wg.Go(func() { got[i] = pushChunks(t, d, pcm, rate, size) })
	}

	d := newDetector(t, newEngine(t, Options{Workers: 1}))
	pushChunks(t, d, pcm[:rate/2], rate, rate)
	var want []Detection
	for _, c := range loadClips(t) {
		hits := pushChunks(t, d, c.pcm, rate, rate/100)
		if len(hits) != c.hits {
			t.Errorf("%s: %d detections, want %d", c.name, len(hits), c.hits)
		}
		want = append(want, hits...)
	}
	wg.Wait()
	for i, size := range sizes {
		if !slices.Equal(got[i], want) {
			t.Errorf("chunk size %d: %v\nwant %v", size, got[i], want)
		}
	}
}

func TestResetAndTakePeak(t *testing.T) {
	t.Parallel()
	d := newDetector(t, newEngine(t, Options{Workers: 1}))
	c := loadClips(t)[0]
	first := pushChunks(t, d, c.pcm, c.rate, 512)
	peak := d.TakePeak()
	if len(first) != 1 || peak < first[0].Score {
		t.Fatalf("detections %v, peak %v", first, peak)
	}
	if peak := d.TakePeak(); peak != 0 {
		t.Errorf("peak after it was taken %v, want 0", peak)
	}
	d.Reset()
	again, err := d.PushFloat32(toFloat(c.pcm), c.rate)
	if err != nil || !slices.Equal(first, again) {
		t.Errorf("float after Reset %v (%v), want %v", again, err, first)
	}
	if p := d.TakePeak(); p != peak {
		t.Errorf("float peak %v, want %v", p, peak)
	}
}

func TestConfig(t *testing.T) {
	t.Parallel()
	ctx := context.Background()
	if _, err := New(ctx, Options{Workers: -1}); !errors.Is(err, ErrConfig) {
		t.Errorf("Workers -1: %v", err)
	}
	file := filepath.Join(t.TempDir(), "file")
	if err := os.WriteFile(file, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := New(ctx, Options{CacheDir: file}); !errors.Is(err, ErrConfig) {
		t.Errorf("CacheDir is a file: %v", err)
	}

	e := newEngine(t, Options{Workers: 1})
	nan := float32(math.NaN())
	for _, c := range []Config{
		{Sensitivity: 2}, {Sensitivity: -1}, {Threshold: -0.1}, {Threshold: 1.1}, {Threshold: nan},
		{Cooldown: -time.Second}, {Cooldown: 50 * 24 * time.Hour},
	} {
		if _, err := e.NewDetector(c); !errors.Is(err, ErrConfig) {
			t.Errorf("%+v: %v", c, err)
		}
	}

	// The configuration must reach the engine: a low threshold is crossed earlier, and a one-hour cooldown swallows the
	// second wake phrase.
	c := loadClips(t)[0]
	twice := slices.Concat(c.pcm, c.pcm)
	run := func(config Config) []Detection {
		d, err := e.NewDetector(config)
		if err != nil {
			t.Fatal(err)
		}
		defer d.Close()
		return pushChunks(t, d, twice, c.rate, c.rate)
	}
	normal, high := run(Config{}), run(Config{Sensitivity: High})
	low, long := run(Config{Threshold: 0.01}), run(Config{Cooldown: time.Hour})
	if len(normal) != 2 || len(high) != 2 || len(low) != 2 || len(long) != 1 {
		t.Fatalf("Normal %v, High %v, threshold 0.01 %v, one-hour cooldown %v", normal, high, low, long)
	}
	if low[0].At > high[0].At || high[0].At > normal[0].At || low[0].At == normal[0].At {
		t.Errorf("threshold 0.01 %v, High %v, Normal %v: want later each time", low[0], high[0], normal[0])
	}
}

func TestBadAudio(t *testing.T) {
	t.Parallel()
	d := newDetector(t, newEngine(t, Options{Workers: 1}))
	c := loadClips(t)[0]
	rates := []int{math.MinInt, -1, 0, 7999, 192_001}
	if wraps := int64(1<<32 + 16_000); math.MaxInt > math.MaxInt32 { // becomes 16,000 if cut to 32 bits
		rates = append(rates, int(wraps))
	}
	for _, rate := range rates {
		for _, pcm := range [][]int16{nil, c.pcm} {
			if _, err := d.Push(pcm, rate); !errors.Is(err, ErrSampleRate) {
				t.Errorf("rate %d: %v", rate, err)
			}
		}
	}
	raw := make([]float32, len(c.pcm))
	for i, v := range c.pcm {
		raw[i] = float32(v)
	}
	if _, err := d.PushFloat32(raw, c.rate); !errors.Is(err, ErrSamplesOutOfRange) {
		t.Errorf("float not divided by 32768: %v", err)
	}
	if hits, err := d.Push(nil, c.rate); err != nil || hits != nil {
		t.Errorf("empty slice: %v, %v", hits, err)
	}
	if hits, err := d.PushFloat32([]float32{}, c.rate); err != nil || hits != nil {
		t.Errorf("empty slice: %v, %v", hits, err)
	}
	// Rejected audio must not leave a trace.
	want := pushChunks(t, newDetector(t, newEngine(t, Options{Workers: 1})), c.pcm, c.rate, 512)
	if got := pushChunks(t, d, c.pcm, c.rate, 512); len(got) != 1 || !slices.Equal(got, want) {
		t.Errorf("after bad audio %v, want %v", got, want)
	}
}

// The lowest and highest rates fill the audio buffer by different amounts.
func TestSampleRateLimits(t *testing.T) {
	t.Parallel()
	d := newDetector(t, newEngine(t, Options{Workers: 1}))
	for _, rate := range []int{8_000, 192_000} {
		if _, err := d.Push(make([]int16, rate), rate); err != nil {
			t.Errorf("%d Hz: %v", rate, err)
		}
		if _, err := d.PushFloat32(make([]float32, rate), rate); err != nil {
			t.Errorf("%d Hz float: %v", rate, err)
		}
	}
}

// Ten minutes of audio in one call: the result is still correct, and WASM memory does not grow with it.
func TestTenMinutesAtOnce(t *testing.T) {
	t.Parallel()
	d := newDetector(t, newEngine(t, Options{Workers: 1}))
	c := loadClips(t)[0]
	long := make([]int16, 10*60*c.rate)
	start := len(long) - len(c.pcm)
	copy(long[start:], c.pcm)
	before := d.in.module.Memory().Size()
	hits, err := d.Push(long, c.rate)
	if err != nil {
		t.Fatal(err)
	}
	from := time.Duration(start) * time.Second / time.Duration(c.rate)
	if len(hits) != 1 || hits[0].At < from || hits[0].At > 10*time.Minute {
		t.Errorf("detections %v, want one after %v", hits, from)
	}
	if grown := d.in.module.Memory().Size() - before; grown > 1<<20 {
		t.Errorf("WASM memory grew by %d bytes", grown)
	}
}

// Each detector gets its own instance until Workers runs out, so that they do not queue for one core.
func TestDetectorsSpreadAcrossInstances(t *testing.T) {
	t.Parallel()
	e := newEngine(t, Options{Workers: 3})
	var all []*Detector
	for range 7 {
		all = append(all, newDetector(t, e))
	}
	var load []int32
	for _, in := range e.instances {
		load = append(load, in.detectors.Load())
	}
	if slices.Sort(load); !slices.Equal(load, []int32{2, 2, 3}) {
		t.Errorf("spread %v", load)
	}
	for _, d := range all {
		d.Close()
	}
	newDetector(t, e)
	if len(e.instances) != 3 {
		t.Errorf("%d instances, want the idle one to be reused", len(e.instances))
	}
}

func TestSixtyDetectorsAtOnce(t *testing.T) {
	t.Parallel()
	const workers = 4
	e := newEngine(t, Options{Workers: workers})
	all := loadClips(t)
	var wg sync.WaitGroup
	for i := range 60 {
		c := all[i%len(all)]
		wg.Go(func() {
			d, err := e.NewDetector(Config{})
			if err != nil {
				t.Error(err)
				return
			}
			defer d.Close()
			if i%6 == 5 { // closed by another goroutine partway through
				wg.Go(func() {
					time.Sleep(time.Duration(i) * time.Millisecond)
					d.Close()
				})
				for range 100 {
					if _, err := d.Push(c.pcm, c.rate); err != nil {
						if !errors.Is(err, ErrClosed) {
							t.Errorf("after Close: %v", err)
						}
						return
					}
				}
				t.Error("Close did not stop Push")
				return
			}
			n := 0
			for _, part := range [][]int16{make([]int16, c.rate/2), c.pcm} {
				for chunk := range slices.Chunk(part, c.rate/50) {
					hits, err := d.Push(chunk, c.rate)
					if err != nil {
						t.Error(err)
						return
					}
					n += len(hits)
				}
			}
			if n != c.hits {
				t.Errorf("%s: %d detections, want %d", c.name, n, c.hits)
			}
		})
	}
	wg.Wait()
	if len(e.instances) != workers {
		t.Errorf("%d instances, want %d", len(e.instances), workers)
	}
	for _, in := range e.instances {
		if n := in.detectors.Load(); n != 0 {
			t.Errorf("%d detectors left", n)
		}
	}
}

// Using one detector concurrently is a mistake by the caller, but it must not break other detectors.
func TestConcurrentUseOfOneDetector(t *testing.T) {
	t.Parallel()
	e := newEngine(t, Options{Workers: 1})
	shared, neighbour := newDetector(t, e), newDetector(t, e)
	c := loadClips(t)[0]
	var wg sync.WaitGroup
	for range 4 {
		wg.Go(func() {
			for chunk := range slices.Chunk(c.pcm, 160) {
				if _, err := shared.Push(chunk, c.rate); err != nil {
					t.Error(err)
				}
				shared.TakePeak()
			}
			shared.Reset()
		})
	}
	hits := pushChunks(t, neighbour, c.pcm, c.rate, 160)
	wg.Wait()
	if len(hits) != 1 {
		t.Errorf("other detector: %v, want one detection", hits)
	}
}

func TestEngineCloseWhileRunning(t *testing.T) {
	t.Parallel()
	ctx := context.Background()
	e, err := New(ctx, Options{Workers: 2, CacheDir: sharedCache})
	if err != nil {
		t.Fatal(err)
	}
	c := loadClips(t)[0]
	var wg, started sync.WaitGroup
	for range 20 {
		d, err := e.NewDetector(Config{})
		if err != nil {
			t.Fatal(err)
		}
		started.Add(1)
		wg.Go(func() {
			_, err := d.Push(c.pcm[:c.rate/10], c.rate)
			started.Done()
			for err == nil {
				_, err = d.Push(c.pcm, c.rate)
			}
			if !errors.Is(err, ErrClosed) {
				t.Errorf("Push after Engine.Close: %v", err)
			}
			if d.TakePeak() != 0 {
				t.Error("TakePeak after Engine.Close is not 0")
			}
			d.Reset()
			for range 2 {
				if err := d.Close(); err != nil {
					t.Error(err)
				}
			}
		})
	}
	started.Wait()
	for range 2 {
		if err := e.Close(ctx); err != nil {
			t.Error(err)
		}
	}
	wg.Wait()
	if _, err := e.NewDetector(Config{}); !errors.Is(err, ErrClosed) {
		t.Errorf("NewDetector after Close: %v", err)
	}
}

// A real trap: the detector pointer is corrupted, so that WASM reads outside its memory.
func TestTrapBreaksOnlyItsInstance(t *testing.T) {
	t.Parallel()
	e := newEngine(t, Options{Workers: 1})
	broken, neighbour := newDetector(t, e), newDetector(t, e)
	c := loadClips(t)[0]
	good := broken.ptr
	broken.ptr = math.MaxUint32 - 15
	if _, err := broken.Push(c.pcm, c.rate); !errors.Is(err, ErrInternal) {
		t.Fatalf("trap: %v", err)
	}
	broken.ptr = good
	for _, d := range []*Detector{broken, neighbour} {
		if _, err := d.Push(c.pcm, c.rate); !errors.Is(err, ErrInternal) {
			t.Errorf("broken instance: %v", err)
		}
		if err := d.Close(); err != nil {
			t.Error(err)
		}
	}
	fresh := newDetector(t, e)
	if hits := pushChunks(t, fresh, c.pcm, c.rate, 512); len(hits) != 1 {
		t.Errorf("new instance: %v, want one detection", hits)
	}
}

func TestCacheDir(t *testing.T) {
	t.Parallel()
	dir := filepath.Join(t.TempDir(), "new", "cache")
	c := loadClips(t)[0]
	for range 2 {
		e := newEngine(t, Options{Workers: 1, CacheDir: dir})
		if hits := pushChunks(t, newDetector(t, e), c.pcm, c.rate, 512); len(hits) != 1 {
			t.Errorf("%v, want one detection", hits)
		}
	}
	files := 0
	filepath.WalkDir(dir, func(_ string, f os.DirEntry, err error) error {
		if err == nil && !f.IsDir() {
			files++
		}
		return err
	})
	if files != 1 {
		t.Errorf("%d cache files, want 1", files)
	}
}

// A power cut while the cache is written can leave an empty or cut-off file. The service must still be able to start.
func TestCorruptCacheIsIgnored(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	newEngine(t, Options{Workers: 1, CacheDir: dir})
	var file string
	filepath.WalkDir(dir, func(path string, f os.DirEntry, err error) error {
		if err == nil && !f.IsDir() {
			file = path
		}
		return err
	})
	good, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	flipped := slices.Clone(good)
	flipped[len(flipped)/2] ^= 0xff
	c := loadClips(t)[0]
	for name, content := range map[string][]byte{"empty": nil, "cut off": good[:len(good)/2], "changed": flipped} {
		if err := os.WriteFile(file, content, 0o600); err != nil {
			t.Fatal(err)
		}
		e := newEngine(t, Options{Workers: 1, CacheDir: dir})
		if hits := pushChunks(t, newDetector(t, e), c.pcm, c.rate, 512); len(hits) != 1 {
			t.Errorf("cache %s: %v, want one detection", name, hits)
		}
	}
}

// One model step: 320 ms of 16 kHz audio.
func BenchmarkStep(b *testing.B) {
	d := newDetector(b, newEngine(b, Options{Workers: 1}))
	pcm, rate := stream(b)
	step := rate * 320 / 1000
	b.ReportAllocs()
	for i := 0; b.Loop(); i++ {
		at := i * step % (len(pcm) - step)
		if _, err := d.Push(pcm[at:at+step], rate); err != nil {
			b.Fatal(err)
		}
	}
	perStep := float64(b.Elapsed().Microseconds()) / 1000 / float64(b.N)
	b.ReportMetric(perStep/0.32, "ms/audio-second")
}
