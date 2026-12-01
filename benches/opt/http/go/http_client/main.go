package main

import (
	"crypto/tls"
	"crypto/x509"
	"fmt"
	"io"
	"net/http"
	"os"
	"strconv"
	"time"
	"unicode/utf8"
)

func die(message string, err error) {
	fmt.Fprintf(os.Stderr, "%s: %v\n", message, err)
	os.Exit(1)
}

func main() {
	if len(os.Args) != 4 {
		die("usage", fmt.Errorf("http-client URL CA MAX_BODY"))
	}
	url := os.Args[1]
	caPEM, err := os.ReadFile(os.Args[2])
	if err != nil {
		die("read CA", err)
	}
	maxBody, err := strconv.ParseInt(os.Args[3], 10, 64)
	if err != nil {
		die("parse body limit", err)
	}
	roots := x509.NewCertPool()
	if !roots.AppendCertsFromPEM(caPEM) {
		die("parse CA", fmt.Errorf("no certificate found"))
	}
	transport := &http.Transport{
		TLSClientConfig: &tls.Config{
			MinVersion: tls.VersionTLS12,
			RootCAs:    roots,
		},
		DisableKeepAlives: true,
	}
	client := &http.Client{
		Transport: transport,
		Timeout:   10 * time.Second,
	}
	response, err := client.Get(url)
	if err != nil {
		die("GET", err)
	}
	defer response.Body.Close()
	body, err := io.ReadAll(io.LimitReader(response.Body, maxBody+1))
	if err != nil {
		die("read body", err)
	}
	if int64(len(body)) > maxBody {
		die("body limit", fmt.Errorf("response exceeds %d bytes", maxBody))
	}
	if response.StatusCode != http.StatusOK {
		die("status", fmt.Errorf("unexpected status %d", response.StatusCode))
	}
	fmt.Println(utf8.RuneCount(body))
}
