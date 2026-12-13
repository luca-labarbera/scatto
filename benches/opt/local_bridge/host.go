package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"reflect"
	"strconv"
	"time"
)

func run(args []string) error {
	if len(args) != 5 {
		return fmt.Errorf("expected worker path, binary digest, codec iterations, calls and timeout")
	}
	digest, err := hex.DecodeString(args[1])
	if err != nil || len(digest) != sha256.Size {
		return fmt.Errorf("invalid binary digest")
	}
	codecIterations, err := strconv.Atoi(args[2])
	if err != nil || codecIterations < 1 {
		return fmt.Errorf("invalid codec iterations")
	}
	calls, err := strconv.Atoi(args[3])
	if err != nil || calls < 1 {
		return fmt.Errorf("invalid calls")
	}
	timeout, err := strconv.Atoi(args[4])
	if err != nil || timeout < 1 || timeout > 60000 {
		return fmt.Errorf("invalid timeout")
	}
	client, err := NewBridgeClient(args[0], [sha256.Size]byte(digest))
	if err != nil {
		return err
	}
	title := "è"
	request := Payload{
		Buckets: map[string][]*Item{"è": {{Wide: 9007199254740993, Small: -2147483648, Label: "è", Mark: Mark{}.NewNamed(Details{Title: &title})}, nil}},
		Empty:   []bool{},
		Labels:  map[string]string{},
	}
	start := time.Now()
	for range codecIterations {
		budget := bridgeFrameLimit
		value, ok := bridgeEncodeRecordPayload(request, &budget)
		if !ok {
			return fmt.Errorf("typed payload failed validation")
		}
		data, err := json.Marshal(value)
		if err != nil || len(data) > bridgeFrameLimit {
			return fmt.Errorf("invalid encoded payload")
		}
		reply, ok := bridgeDecodeRecordPayload(data)
		if !ok || !reflect.DeepEqual(request, reply) {
			return fmt.Errorf("invalid codec reply")
		}
	}
	fmt.Println(time.Since(start).Nanoseconds())

	ctx := context.Background()
	start = time.Now()
	for range calls {
		reply, err := client.Echo(ctx, request, time.Duration(timeout)*time.Millisecond)
		if err != nil {
			return err
		}
		if !reflect.DeepEqual(request, reply) {
			return fmt.Errorf("invalid worker reply")
		}
	}
	fmt.Println(time.Since(start).Nanoseconds())
	return nil
}

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
