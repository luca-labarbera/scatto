package main

import (
	"context"
	"os"
)

type service struct{}

func (service) Echo(ctx context.Context, request EchoRequest) (EchoReply, *BridgeError) {
	if !request.Enabled {
		return EchoReply{}, &BridgeError{Code: "Disabled", Message: "Operation disabled"}
	}
	return EchoReply{Value: request.Value, Label: request.Label, Offset: request.Offset}, nil
}

func (service) Ping(ctx context.Context, request Ping) (Ping, *BridgeError) {
	return request, nil
}

func (service) Inspect(_ context.Context, request Inspection) (Inspection, *BridgeError) {
	return request, nil
}

func main() {
	if err := ServeBridge(service{}); err != nil {
		os.Exit(1)
	}
}
