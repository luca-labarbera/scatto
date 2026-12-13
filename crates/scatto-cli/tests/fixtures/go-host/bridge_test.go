package main

import (
	"context"
	"crypto/sha256"
	"errors"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

func fixtureClient(t *testing.T, path string) *BridgeClient {
	t.Helper()
	binary, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	client, err := NewBridgeClient(path, sha256.Sum256(binary))
	if err != nil {
		t.Fatal(err)
	}
	return client
}

func TestScattoWorker(t *testing.T) {
	path := os.Getenv("SCATTO_WORKER_FIXTURE")
	client := fixtureClient(t, path)
	ctx := context.Background()
	if reply, err := client.Ping(ctx, Ping{Ready: true}, time.Second); err != nil || !reply.Ready {
		t.Fatalf("ping = %#v, %v", reply, err)
	}
	for _, value := range []int64{math.MinInt64, 9007199254740993, math.MaxInt64} {
		reply, err := client.Echo(ctx, EchoRequest{Value: value, Label: "caffè", Enabled: true, Offset: math.MinInt32}, time.Second)
		if err != nil || reply.Value != value || reply.Label != "caffè" || reply.Offset != math.MinInt32 {
			t.Fatalf("echo = %#v, %v", reply, err)
		}
	}
	_, err := client.Echo(ctx, EchoRequest{}, time.Second)
	var remote *BridgeError
	if !errors.As(err, &remote) || remote.Code != "Disabled" || remote.Retryable {
		t.Fatalf("application error = %v", err)
	}
	for _, label := range []string{"0123456789abcde☀", "\xff"} {
		if _, err := client.Echo(ctx, EchoRequest{Label: label}, time.Second); !errors.Is(err, ErrBridgeRequest) {
			t.Fatalf("invalid label approved: %v", err)
		}
	}
	client.digest[0] ^= 1
	if _, err := client.Ping(ctx, Ping{}, time.Second); !errors.Is(err, ErrBridgeDenied) {
		t.Fatalf("mismatched pin: %v", err)
	}
	client.digest[0] ^= 1
	symlink := filepath.Join(t.TempDir(), "link")
	if err := os.Symlink(path, symlink); err != nil {
		t.Fatal(err)
	}
	client.path = symlink
	if _, err := client.Ping(ctx, Ping{}, time.Second); !errors.Is(err, ErrBridgeDenied) {
		t.Fatalf("symlink accepted: %v", err)
	}
	script := filepath.Join(t.TempDir(), "script")
	if err := os.WriteFile(script, []byte("#!/bin/sh\nexit 0\n"), 0700); err != nil {
		t.Fatal(err)
	}
	if _, err := fixtureClient(t, script).Ping(ctx, Ping{}, time.Second); !errors.Is(err, ErrBridgeDenied) {
		t.Fatalf("script accepted: %v", err)
	}
	dir := t.TempDir()
	input := filepath.Join(dir, "request.json")
	if err := os.WriteFile(input, []byte(`{"ready":true}`), 0600); err != nil {
		t.Fatal(err)
	}
	call := func(digest string) []byte {
		t.Helper()
		cmd := exec.Command(path, digest, "ping")
		cmd.Dir = dir
		cmd.Env = []string{"SCATTO_ENV_ARGS_ALLOWED=1", "SCATTO_FS_READ_ROOT_COUNT=1", "SCATTO_FS_READ_ROOT_0=" + input}
		output, err := cmd.Output()
		if err != nil {
			t.Fatal(err)
		}
		return output
	}
	if output := call("wrong-interface"); len(output) != 0 {
		t.Fatalf("wrong IDL produced a response: %q", output)
	}
	if output := call(BridgeDigest); len(output) == 0 {
		t.Fatal("expected the matching IDL to produce a response")
	}
	for _, body := range []string{`{"ready":true,"unknown":0}`, `{"ready":true,"ready":false}`} {
		if err := os.WriteFile(input, []byte(body), 0600); err != nil {
			t.Fatal(err)
		}
		if output := call(BridgeDigest); len(output) != 0 {
			t.Fatalf("invalid request produced a response: %q", output)
		}
	}

}

func TestScattoWorkerFailures(t *testing.T) {
	tmp := t.TempDir()
	t.Setenv("TMPDIR", tmp)
	client := fixtureClient(t, os.Getenv("SCATTO_BAD_WORKER_FIXTURE"))
	ctx := context.Background()
	if reply, err := client.Echo(ctx, EchoRequest{}, time.Second); err != nil || reply.Value != 1 || reply.Offset != math.MaxInt32 {
		t.Fatalf("fixture launch or permission mismatch: %#v %v", reply, err)
	}
	for label, expected := range map[string]error{
		"leading-zero": ErrBridgeProtocol, "i32-fraction": ErrBridgeProtocol, "duplicate": ErrBridgeProtocol, "surrogate": ErrBridgeProtocol,
		"unknown-code": ErrBridgeProtocol, "extra": ErrBridgeProtocol, "stderr": ErrBridgeLimit, "stdout": ErrBridgeLimit,
	} {
		_, err := client.Echo(ctx, EchoRequest{Label: label}, time.Second)
		if !errors.Is(err, expected) {
			t.Errorf("%s: expected %v, got %v", label, expected, err)
		}
	}
	var exited *exec.ExitError
	if _, err := client.Echo(ctx, EchoRequest{Label: "crash"}, time.Second); !errors.As(err, &exited) {
		t.Errorf("expected worker crash, got %v", err)
	}
	if _, err := client.Echo(ctx, EchoRequest{Label: "hang"}, 250*time.Millisecond); !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("expected deadline, got %v", err)
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	timer := time.AfterFunc(250*time.Millisecond, cancel)
	defer timer.Stop()
	if _, err := client.Echo(ctx, EchoRequest{Label: "hang"}, 2*time.Second); !errors.Is(err, context.Canceled) {
		t.Errorf("expected cancellation, got %v", err)
	}
	if entries, err := os.ReadDir(tmp); err != nil || len(entries) != 0 {
		t.Fatalf("staging directories left behind: %v %v", entries, err)
	}
}
