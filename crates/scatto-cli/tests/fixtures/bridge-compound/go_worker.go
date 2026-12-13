package main

import (
	"context"
	"os"
)

type worker struct{}

func (worker) Echo(_ context.Context, payload Payload) (Payload, *BridgeError) {
	return payload, nil
}

func main() {
	if ServeBridge(worker{}) != nil {
		os.Exit(1)
	}
}
