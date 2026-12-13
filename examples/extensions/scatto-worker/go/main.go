package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"time"
)

func run(args []string) error {
	if len(args) != 2 {
		return errors.New("expected absolute worker path and approved SHA-256")
	}
	approved, err := hex.DecodeString(args[1])
	if err != nil || len(approved) != sha256.Size {
		return errors.New("invalid approved SHA-256")
	}
	client, err := NewBridgeClient(args[0], [sha256.Size]byte(approved))
	if err != nil {
		return err
	}
	ctx := context.Background()
	ping, err := client.Ping(ctx, Ping{Ready: true}, 2*time.Second)
	if err != nil {
		return err
	}
	reply, err := client.Echo(ctx, EchoRequest{Value: 9007199254740993, Label: "caffè", Enabled: true, Offset: -2147483648}, 2*time.Second)
	if err != nil {
		return err
	}
	fmt.Printf("%t\n%d\n%s\n%d\n", ping.Ready, reply.Value, reply.Label, reply.Offset)
	return nil
}

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
