package main

import (
	"context"
	"crypto/sha256"
	"os"
	"testing"
	"time"
)

func TestCompoundGoHost(t *testing.T) {
	path := os.Getenv("SCATTO_WORKER_FIXTURE")
	executable, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	client, err := NewBridgeClient(path, sha256.Sum256(executable))
	if err != nil {
		t.Fatal(err)
	}
	reply, err := client.Echo(context.Background(), Payload{
		Buckets: map[string][]*Item{"è": {{Wide: -9223372036854775808, Small: 2147483647, Label: "è", Mark: Mark{}.NewCodes([]int32{-1, 0, 2147483647})}, nil}},
	}, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	items := reply.Buckets["è"]
	if len(items) != 2 || items[0] == nil || items[0].Wide != -9223372036854775808 ||
		items[0].Small != 2147483647 || items[0].Label != "è" || items[1] != nil || reply.Note != nil ||
		reply.Empty == nil || len(reply.Empty) != 0 || reply.Labels == nil || len(reply.Labels) != 0 {
		t.Fatalf("invalid reply: %+v", reply)
	}
	codes, ok := items[0].Mark.AsCodes()
	if !ok || len(codes) != 3 || codes[0] != -1 || codes[1] != 0 || codes[2] != 2147483647 {
		t.Fatalf("invalid codes: %v", codes)
	}
}
