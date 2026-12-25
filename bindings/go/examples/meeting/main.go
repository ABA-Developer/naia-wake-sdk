// Example server for a meeting assistant: one HTTP request per participant.
//
//	go run ./examples/meeting -addr :8080
//	ffmpeg -i participant.wav -f s16le -ac 1 -ar 16000 - | curl -sNT - -X POST 'localhost:8080/streams?rate=16000'
//
// The request body is a continuous stream of 16-bit little-endian mono PCM. Each time NAIA is called, the server
// immediately sends one line of JSON.
package main

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"flag"
	"io"
	"log"
	"net/http"
	"slices"
	"strconv"
	"time"

	naiawake "github.com/ABA-Developer/naia-wake-sdk/bindings/go"
)

func main() {
	addr := flag.String("addr", ":8080", "server address")
	cache := flag.String("cache", "", "compilation cache folder, so that later starts are lighter")
	flag.Parse()

	ctx := context.Background()
	engine, err := naiawake.New(ctx, naiawake.Options{CacheDir: *cache})
	if err != nil {
		log.Fatal(err)
	}
	defer engine.Close(ctx)

	http.HandleFunc("POST /streams", func(w http.ResponseWriter, r *http.Request) { stream(engine, w, r) })
	server := &http.Server{Addr: *addr, ReadHeaderTimeout: 10 * time.Second}
	log.Printf("listening on %s", *addr)
	log.Print(server.ListenAndServe())
}

func stream(engine *naiawake.Engine, w http.ResponseWriter, r *http.Request) {
	rate, err := strconv.Atoi(r.URL.Query().Get("rate"))
	if err != nil || !slices.Contains([]int{8_000, 16_000, 24_000, 32_000, 44_100, 48_000}, rate) {
		http.Error(w, "rate must be a common sample rate, for example ?rate=16000", http.StatusBadRequest)
		return
	}
	detector, err := engine.NewDetector(naiawake.Config{})
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	defer detector.Close()

	// Without this, HTTP/1.1 waits for the end of the request body before it sends the first response.
	control := http.NewResponseController(w)
	if err := control.EnableFullDuplex(); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "application/x-ndjson")

	raw := make([]byte, rate/10*2) // 100 ms
	pcm := make([]int16, len(raw)/2)
	out := json.NewEncoder(w)
	for {
		n, readErr := io.ReadFull(r.Body, raw)
		for i := range n / 2 {
			pcm[i] = int16(binary.LittleEndian.Uint16(raw[i*2:]))
		}
		hits, err := detector.Push(pcm[:n/2], rate)
		if err != nil {
			log.Print(err)
			return
		}
		for _, hit := range hits {
			out.Encode(map[string]any{"at_ms": hit.At.Milliseconds(), "score": hit.Score})
		}
		// The headers go out only here, after we start reading the body. Any earlier, and clients that use
		// "Expect: 100-continue" (such as curl) think the request was answered and stop sending audio.
		control.Flush()
		if readErr != nil {
			if !errors.Is(readErr, io.EOF) && !errors.Is(readErr, io.ErrUnexpectedEOF) {
				log.Print(readErr)
			}
			return
		}
	}
}
