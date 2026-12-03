package main

import (
	"crypto/tls"
	"crypto/x509"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"time"

	_ "github.com/mattn/go-sqlite3"
)

type page struct {
	ID    int64  `json:"id"`
	Value string `json:"value"`
	Next  string `json:"next"`
}

const batchSize = 16

func persistBatch(db *sql.DB, batch []page) error {
	tx, err := db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	insert, err := tx.Prepare("INSERT INTO pages(id, value) VALUES (?, ?)")
	if err != nil {
		return err
	}
	for _, item := range batch {
		if _, err = insert.Exec(item.ID, item.Value); err != nil {
			insert.Close()
			return err
		}
	}
	if err = insert.Close(); err != nil {
		return err
	}
	return tx.Commit()
}

func run(databasePath, seedURL, caPath, profile string) error {
	if profile != "close" && profile != "keep-alive" {
		return fmt.Errorf("HTTP profile must be close or keep-alive")
	}
	keepAlive := profile == "keep-alive"
	ca, err := os.ReadFile(caPath)
	if err != nil {
		return err
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(ca) {
		return fmt.Errorf("invalid CA certificate")
	}
	transport := &http.Transport{
		TLSClientConfig:     &tls.Config{RootCAs: pool, MinVersion: tls.VersionTLS12},
		MaxIdleConns:        1,
		MaxIdleConnsPerHost: 1,
		IdleConnTimeout:     15 * time.Second,
		DisableKeepAlives:   !keepAlive,
	}
	client := &http.Client{Transport: transport, Timeout: 10 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	defer transport.CloseIdleConnections()
	sqliteOpenStarted := time.Now()
	initialDB, err := sql.Open("sqlite3", databasePath)
	if err != nil {
		return err
	}
	defer initialDB.Close()
	initialDB.SetMaxOpenConns(1)
	initialDB.SetMaxIdleConns(1)
	initialDB.SetConnMaxIdleTime(15 * time.Second)
	if _, err = initialDB.Exec("CREATE TABLE pages (id INTEGER PRIMARY KEY, value TEXT NOT NULL)"); err != nil {
		return err
	}
	sqliteOpenMS := time.Since(sqliteOpenStarted).Seconds() * 1000
	var sqliteInsertMS float64
	url := seedURL
	var count, checksum int64
	var fetchMS, jsonDecodeMS float64
	batch := make([]page, 0, batchSize)
	for url != "" {
		fetchStarted := time.Now()
		resp, requestErr := client.Get(url)
		if requestErr != nil {
			return requestErr
		}
		if resp.StatusCode != http.StatusOK {
			resp.Body.Close()
			return fmt.Errorf("HTTP status %d", resp.StatusCode)
		}
		body, readErr := io.ReadAll(io.LimitReader(resp.Body, 1_052_673))
		closeErr := resp.Body.Close()
		if readErr != nil || closeErr != nil || len(body) > 1_052_672 {
			return fmt.Errorf("bounded response read failed: %v %v", readErr, closeErr)
		}
		fetchMS += time.Since(fetchStarted).Seconds() * 1000
		decodeStarted := time.Now()
		var item page
		if err = json.Unmarshal(body, &item); err != nil {
			return err
		}
		if item.ID < 1 || item.Value == "" {
			return fmt.Errorf("invalid page payload")
		}
		url = item.Next
		jsonDecodeMS += time.Since(decodeStarted).Seconds() * 1000
		batch = append(batch, item)
		count++
		checksum += item.ID
		if len(batch) == batchSize {
			insertStarted := time.Now()
			if err = persistBatch(initialDB, batch); err != nil {
				return err
			}
			sqliteInsertMS += time.Since(insertStarted).Seconds() * 1000
			batch = batch[:0]
		}
		if count > 10_000 {
			return fmt.Errorf("crawl page limit exceeded")
		}
	}
	if len(batch) > 0 {
		insertStarted := time.Now()
		if err = persistBatch(initialDB, batch); err != nil {
			return err
		}
		sqliteInsertMS += time.Since(insertStarted).Seconds() * 1000
	}
	var storedCount, storedSum int64
	var sqliteVersion string
	verifyStarted := time.Now()
	if err = initialDB.QueryRow("SELECT count(*), coalesce(sum(id), 0), sqlite_version() FROM pages").Scan(&storedCount, &storedSum, &sqliteVersion); err != nil {
		return err
	}
	if storedCount != count || storedSum != checksum {
		return fmt.Errorf("SQLite verification mismatch")
	}
	sqliteVerifyMS := time.Since(verifyStarted).Seconds() * 1000
	fmt.Printf("%d\n%d\n%s\n%.3f\n%.3f\n%.3f\n%.3f\n%.3f\n", storedCount, storedSum, sqliteVersion, fetchMS, jsonDecodeMS, sqliteOpenMS, sqliteInsertMS, sqliteVerifyMS)
	return nil
}

func main() {
	if len(os.Args) != 5 {
		fmt.Fprintln(os.Stderr, "usage: crawler DATABASE SEED_URL CA_PEM HTTP_PROFILE")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2], os.Args[3], os.Args[4]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
