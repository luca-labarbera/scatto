package main

import (
	"bytes"
	"context"
	"encoding/json"
	"strings"
	"testing"
)

type echoHandler struct{ calls int }

func (h *echoHandler) Echo(_ context.Context, payload Payload) (Payload, *BridgeError) {
	h.calls++
	return payload, nil
}

func TestCompoundDispatch(t *testing.T) {
	const input = `{"buckets":{"è":[{"wide":"9007199254740993","small":-2147483648.0,"label":"è","mark":{"tag":"Named","value":{"title":"è"}}},null]},"note":null,"empty":[],"labels":{}}`
	dispatch := func(input string) (*echoHandler, any, error) {
		handler := &echoHandler{}
		reply, _, err := bridgeDispatch(context.Background(), handler, "echo", json.RawMessage(input))
		return handler, reply, err
	}
	handler, reply, err := dispatch(input)
	encoded, encodeError := json.Marshal(reply)
	if err != nil || encodeError != nil || handler.calls != 1 {
		t.Fatalf("dispatch failed: %v / %v / %d", err, encodeError, handler.calls)
	}
	for _, want := range []string{`"wide":"9007199254740993"`, `"small":-2147483648`, `"note":null`, `"empty":[]`, `"labels":{}`, `"mark":{"tag":"Named","value":{"title":"è"}}`} {
		if !bytes.Contains(encoded, []byte(want)) {
			t.Fatalf("missing %s in %s", want, encoded)
		}
	}
	for _, invalid := range []string{
		strings.Replace(input, `"small":`, `"extra":1,"small":`, 1),
		strings.Replace(input, `"small":`, `"small":1,"sm\u0061ll":`, 1),
		strings.Replace(input, `"è":`, `"è":[],"\u00e8":`, 1),
		strings.Replace(input, "-2147483648.0", "2147483647.00000000001", 1),
		strings.Replace(input, `"9007199254740993"`, "9007199254740993", 1),
		strings.Replace(input, `"label":"è"`, `"label":"😀a"`, 1),
		strings.Replace(input, `"note":null,`, "", 1),
		strings.Replace(input, `"empty":[]`, `"empty":[null]`, 1),
		strings.Replace(input, `"labels":{}`, `"labels":null`, 1),
		strings.Replace(input, `"tag":"Named"`, `"tag":"Empty"`, 1),
		strings.Replace(input, `"title":"è"`, `"title":"😀a"`, 1),
		strings.Replace(input, `"tag":"Named","value":{"title":"è"}`, `"tag":"Codes","value":[null]`, 1),
	} {
		handler, _, err := dispatch(invalid)
		if err == nil || handler.calls != 0 {
			t.Fatalf("accepted malformed value %s", invalid)
		}
	}
}
