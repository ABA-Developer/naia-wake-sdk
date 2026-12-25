# NAIA Wake for Go

Detects the wake phrase "Hi/Halo NAIA" in an audio stream, in a Go backend. It needs no cgo and no internet, and the
model is included in the package. Requires Go 1.25 or later on **amd64 or arm64**; on other architectures the engine is
too slow for realtime audio.

## Install

```sh
go get github.com/ABA-Developer/naia-wake-sdk/bindings/go@v1.2.0
```

`CGO_ENABLED=0` and `scratch` or distroless images work. To build without internet access, run `go mod vendor` and
commit the `vendor/` folder.

## Quick start

```go
package main

import (
	"context"
	"log"

	naiawake "github.com/ABA-Developer/naia-wake-sdk/bindings/go"
)

func main() {
	ctx := context.Background()
	engine, err := naiawake.New(ctx, naiawake.Options{}) // once per process
	if err != nil {
		log.Fatal(err)
	}
	defer engine.Close(ctx)

	detector, err := engine.NewDetector(naiawake.Config{}) // one per participant
	if err != nil {
		log.Fatal(err)
	}
	defer detector.Close()

	for pcm := range audio() { // mono PCM16, in chunks of any size
		hits, err := detector.Push(pcm, 16_000)
		if err != nil {
			log.Fatal(err)
		}
		for _, hit := range hits {
			log.Printf("NAIA called at %v, score %.0f%%", hit.At, hit.Score*100)
		}
	}
}

// Replace audio with your own source, for example a decoded WebRTC track.
func audio() <-chan []int16 {
	out := make(chan []int16)
	close(out)
	return out
}
```

[`examples/meeting`](examples/meeting/main.go) is a complete HTTP server, with one request per participant. From
`bindings/go` in a copy of this repo, start it, then send audio from another terminal:

```sh
go run ./examples/meeting -addr :8080
```

```sh
ffmpeg -i participant.wav -f s16le -ac 1 -ar 16000 - | curl -sNT - -X POST 'localhost:8080/streams?rate=16000'
```

## API

| Function | Purpose |
|---|---|
| `New(ctx, Options)` | Prepares the engine. Once per process is enough |
| `Engine.NewDetector(Config)` | A detector for one audio stream |
| `Engine.Close(ctx)` | Closes the engine and all its detectors |
| `Detector.Push(pcm, rate)` | Sends mono PCM16 and returns the new detections |
| `Detector.PushFloat32(samples, rate)` | The same, for floats from -1 to 1 |
| `Detector.TakePeak()` | The highest score since the last call, for meters and logs |
| `Detector.Reset()` | Starts over, for when the audio stream was interrupted |
| `Detector.Close()` | Releases the detector. One that is never closed holds about 0.5 MB |

| `Config` | Default | Meaning |
|---|---|---|
| `Sensitivity` | `Normal` | `Normal` or `High` |
| `Threshold` | not used | Your own score threshold, above 0 and up to 1. If set, `Sensitivity` is ignored |
| `Cooldown` | 1.5 seconds | Minimum gap between detections |

| `Options` | Default | Meaning |
|---|---|---|
| `Workers` | number of CPUs, up to 4 | Streams processed in parallel, about 21 MB per worker |
| `CacheDir` | empty | Cache folder that brings `New` down from 0.2 to 0.05 seconds. Do not use a folder that other users can write to |

## Errors

Check them with `errors.Is`:

| Error | Cause | What to do |
|---|---|---|
| `ErrSampleRate` | The sample rate is outside 8,000 to 192,000 Hz | Fix the rate; the detector still works |
| `ErrSamplesOutOfRange` | PCM16 was sent to `PushFloat32` without dividing by 32768 | Use `Push` |
| `ErrConfig` | A value in `Config` or `Options` is invalid | Fix the value |
| `ErrClosed` | The detector or the engine is closed | Create a new one |
| `ErrInternal` | The engine failed | Close the detector, then create a new one from the same `Engine` |

## Capacity

- One stream uses about 50 ms of CPU per second of audio. **Plan for 7 to 10 streams per core.**
- A meeting with 20 participants uses about 1.3 cores and 144 MB.
- Raise `Workers` if you serve more than about 30 streams at once.
- If there is not enough CPU, `Push` slows down and audio piles up in your app. Limit the length of your audio queue.

## Things to know

- Send audio **continuously, including during silence**, and in order. Give each participant their own detector, and do
  not mix several people into one.
- When a participant mutes the microphone, send one second of zeros. Otherwise their last wake phrase may be held back.
- If a client chooses the sample rate, allow only 8,000, 16,000, 24,000, 32,000, 44,100, and 48,000 Hz. An unusual rate
  can take 10 MB per detector.

The [main README](../../README.md) explains the score, accuracy, and limits.

## Licence

Source-available under [PolyForm Noncommercial 1.0.0](../../LICENSE.md). Commercial use needs written permission from
Nusapala Berkah Autonomous, and part of the voices behind the model come from non-commercial data; see
[Licence](../../README.md#licence).
