package naiawake_test

import (
	"context"
	"encoding/binary"
	"fmt"
	"log"
	"os"
	"slices"

	naiawake "github.com/ABA-Developer/naia-wake-sdk/bindings/go"
)

func Example() {
	ctx := context.Background()
	engine, err := naiawake.New(ctx, naiawake.Options{}) // once per process
	if err != nil {
		log.Fatal(err)
	}
	defer engine.Close(ctx)

	detector, err := engine.NewDetector(naiawake.Config{}) // one per audio stream
	if err != nil {
		log.Fatal(err)
	}
	defer detector.Close()

	pcm, rate := readWAV("../../testdata/clips/wake/00_hai-naia_l1.wav")
	pcm = append(pcm, make([]int16, rate)...)       // one second of silence, so that the end is processed
	for chunk := range slices.Chunk(pcm, rate/50) { // in an app, these chunks come from the network
		hits, err := detector.Push(chunk, rate)
		if err != nil {
			log.Fatal(err)
		}
		for _, hit := range hits {
			fmt.Println("NAIA called at", hit.At)
		}
	}
	// Output: NAIA called at 800ms
}

// readWAV reads a mono PCM16 WAV file with a 44-byte header.
func readWAV(path string) (pcm []int16, rate int) {
	data, err := os.ReadFile(path)
	if err != nil {
		log.Fatal(err)
	}
	pcm = make([]int16, (len(data)-44)/2)
	if _, err := binary.Decode(data[44:], binary.LittleEndian, pcm); err != nil {
		log.Fatal(err)
	}
	return pcm, int(binary.LittleEndian.Uint32(data[24:]))
}
