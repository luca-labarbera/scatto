package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"strconv"
	"strings"
	"testing"
)

type countedService struct {
	service
	calls int
}

func (s *countedService) Echo(ctx context.Context, request EchoRequest) (EchoReply, *BridgeError) {
	s.calls++
	if _, ok := ctx.Deadline(); !ok {
		panic("missing worker deadline")
	}
	return s.service.Echo(ctx, request)
}

func exchange(t *testing.T, hash, params string, handler *countedService) (*bytes.Buffer, error) {
	t.Helper()
	var in, out bytes.Buffer
	err := bridgeWrite(&in, map[string]any{
		"kind": "hello", "version": 1, "idl_sha256": hash,
		"methods": []string{"echo"}, "max_frame": bridgeFrameLimit,
	})
	if err != nil {
		t.Fatal(err)
	}
	call := "{\"kind\":\"call\",\"method\":\"echo\",\"id\":\"1\",\"timeout_ms\":2000,\"params\":" + params + "}"
	if err := binary.Write(&in, binary.BigEndian, uint32(len(call))); err != nil {
		t.Fatal(err)
	}
	in.WriteString(call)
	return &out, serveBridge(&in, &out, handler)
}

func TestSignedIntegerAndUTF8(t *testing.T) {
	for _, value := range []string{"-9223372036854775808", "9223372036854775807"} {
		input := "{\"value\":\"" + value + "\",\"enabled\":true,\"offset\":0,\"label\":\"😀😀😀😀\"}"
		handler := &countedService{}
		out, err := exchange(t, BridgeDigest, input, handler)
		if err != nil || handler.calls != 1 {
			t.Fatalf("round trip: %v, calls %d", err, handler.calls)
		}
		if _, err := bridgeRead(out); err != nil {
			t.Fatal(err)
		}
		reply, err := bridgeRead(out)
		if err != nil || !bytes.Contains(reply, []byte("\""+value+"\"")) || out.Len() != 0 {
			t.Fatalf("invalid result %q: %v", reply, err)
		}
	}
}

func TestRejectBeforeDispatch(t *testing.T) {
	base := "{\"value\":\"42\",\"label\":\"hello\",\"enabled\":true,\"offset\":0}"
	for _, params := range []string{
		"null",
		"{}",
		strings.Replace(base, "\"42\"", "42", 1),
		strings.Replace(base, "42", "042", 1),
		strings.Replace(base, "42", "9223372036854775808", 1),
		strings.Replace(base, "\"value\"", "\"Value\"", 1),
		strings.Replace(base, "\"value\"", "\"value\":\"7\",\"\\u0076alue\"", 1),
		strings.Replace(base, "\"value\"", "\"extra\":0,\"value\"", 1),
		strings.Replace(base, "hello", "\\ud800", 1),
		strings.Replace(base, "hello", "😀😀😀😀a", 1),
		strings.Replace(base, "true", "null", 1),
	} {
		handler := &countedService{}
		if _, err := exchange(t, BridgeDigest, params, handler); err == nil || handler.calls != 0 {
			t.Fatalf("accepted invalid request %q", params)
		}
	}
	handler := &countedService{}
	if out, err := exchange(t, strings.Repeat("0", 64), base, handler); err == nil || handler.calls != 0 || out.Len() != 0 {
		t.Fatal("accepted a different interface")
	}
}

func TestExactI32AtDispatch(t *testing.T) {
	for _, test := range []struct {
		token string
		want  int32
	}{
		{"-2147483648", -2147483648},
		{"2147483647.0", 2147483647},
		{"-0.0e999999999", 0},
		{"120e-1", 12},
		{"1e+9", 1000000000},
		{"1" + strings.Repeat("0", 200) + "e-200", 1},
	} {
		handler := &countedService{}
		input := `{"value":"42","label":"hello","enabled":true,"offset":` + test.token + "}"
		out, err := exchange(t, BridgeDigest, input, handler)
		if err != nil || handler.calls != 1 {
			t.Fatalf("offset %q: %v, calls %d", test.token, err, handler.calls)
		}
		if _, err := bridgeRead(out); err != nil {
			t.Fatal(err)
		}
		reply, err := bridgeRead(out)
		want := `"offset":` + strconv.FormatInt(int64(test.want), 10)
		if err != nil || !bytes.Contains(reply, []byte(want)) {
			t.Fatalf("offset %q: reply %s, error %v", test.token, reply, err)
		}
	}
	for _, token := range []string{
		"2147483648", "-2147483649", "2147483647.00000000001",
		"1e-999999999", "1e999999999", "0.01", "true", `"42"`, "null",
	} {
		handler := &countedService{}
		input := `{"value":"42","label":"hello","enabled":true,"offset":` + token + "}"
		if _, err := exchange(t, BridgeDigest, input, handler); err == nil || handler.calls != 0 {
			t.Fatalf("accepted invalid offset %q before validation", token)
		}
	}
}

func TestBridgeCompoundDispatch(t *testing.T) {
	const valid = `{"decision":{"tag":"Detailed","value":{"tag":"Offset","value":214748364700e-2}},"note":null,"sequence":"-9223372036854775808"}`
	value, remote, err := bridgeDispatch(context.Background(), service{}, "inspect", []byte(valid))
	if remote != nil || err != nil {
		t.Fatalf("valid compound dispatch: %v %v", remote, err)
	}
	reply := value.(Inspection)
	if reply.Decision == nil || reply.Note != nil || reply.Sequence == nil || *reply.Sequence != -9223372036854775808 {
		t.Fatalf("unexpected nullable fields: %#v", reply)
	}
	detail, ok := reply.Decision.AsDetailed()
	offset, hasOffset := detail.AsOffset()
	if !ok || !hasOffset || offset != 2147483647 {
		t.Fatalf("unexpected nested enum: %#v", detail)
	}
	for _, invalid := range []string{
		`{"note":null,"sequence":null}`,
		`{"decision":null,"note":null,"sequence":2}`,
		`{"decision":null,"note":"1234567è","sequence":null}`,
		`{"decision":{"tag":"Skipped","value":null},"note":null,"sequence":null}`,
		`{"decision":{"tag":"Detailed"},"note":null,"sequence":null}`,
		`{"decision":{"tag":"Detailed","value":null},"note":null,"sequence":null}`,
		`{"decision":{"tag":"Detailed","value":{"tag":"Unknown"}},"note":null,"sequence":null}`,
		`{"decision":{"tag":"Detailed","value":{"tag":"Offset","value":1.0001}},"note":null,"sequence":null}`,
		`{"decision":{"tag":"Detailed","value":{"tag":"Note","tag":"Note","value":null}},"note":null,"sequence":null}`,
		`{"decision":{"tag":"Detailed","value":{"tag":"Note","value":null,"unknown":0}},"note":null,"sequence":null}`,
	} {
		if _, _, err := bridgeDispatch(context.Background(), service{}, "inspect", []byte(invalid)); err == nil {
			t.Errorf("accepted %s", invalid)
		}
	}
}
