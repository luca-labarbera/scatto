package main

import (
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"sort"

	_ "github.com/mattn/go-sqlite3"
)

const reads int64 = 2000
const writes int64 = 128

type report struct {
	SQLiteVersion  string   `json:"sqlite_version"`
	SQLiteSourceID string   `json:"sqlite_source_id"`
	CompileOptions []string `json:"compile_options"`
	ReadChecksum   int64    `json:"read_checksum"`
	RowCount       int64    `json:"row_count"`
	Sum            int64    `json:"sum"`
	ProbeAmount    int64    `json:"probe_amount"`
	ProbeNote      string   `json:"probe_note"`
}

func amount(id int64) int64 { return (id*37 + 11) % 10007 }

func run(path string) (report, error) {
	db, err := sql.Open("sqlite3", path)
	if err != nil {
		return report{}, err
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	var out report
	if err = db.QueryRow("SELECT sqlite_version(), sqlite_source_id()").Scan(&out.SQLiteVersion, &out.SQLiteSourceID); err != nil {
		return out, err
	}
	timed := len(os.Args) > 1 && os.Args[1] == "--timed"
	if !timed {
		for optionIndex := 0; ; optionIndex++ {
			var option string
			if err = db.QueryRow("SELECT coalesce(sqlite_compileoption_get(?), '')", optionIndex).Scan(&option); err != nil {
				return out, err
			}
			if option == "" {
				break
			}
			out.CompileOptions = append(out.CompileOptions, option)
		}
	}
	sort.Strings(out.CompileOptions)
	for i := int64(0); i < reads; i++ {
		id := (i*7919)%10000 + 1
		var value int64
		if err = db.QueryRow("SELECT amount FROM bench_rows WHERE id = ? AND kind = ?", id, id%17).Scan(&value); err != nil {
			return out, err
		}
		out.ReadChecksum += value
	}
	for i := int64(0); i < writes; i++ {
		id := int64(10001) + i
		_, err = db.Exec("INSERT INTO bench_rows(id, kind, amount, note) VALUES (?, ?, ?, ?)", id, id%17, amount(id), "inserted")
		if err != nil {
			return out, err
		}
	}
	if _, err = db.Exec("UPDATE bench_rows SET amount = amount + ?, note = note || ? WHERE id BETWEEN ? AND ?", 7, "-u", 1, writes); err != nil {
		return out, err
	}
	if err = db.QueryRow("SELECT count(*), sum(amount) FROM bench_rows").Scan(&out.RowCount, &out.Sum); err != nil {
		return out, err
	}
	if err = db.QueryRow("SELECT amount, note FROM bench_rows WHERE id = ?", 1).Scan(&out.ProbeAmount, &out.ProbeNote); err != nil {
		return out, err
	}
	return out, nil
}

func main() {
	if len(os.Args) < 2 || len(os.Args) > 3 || (len(os.Args) == 3 && os.Args[1] != "--timed") {
		fmt.Fprintln(os.Stderr, "expected database path")
		os.Exit(2)
	}
	path := os.Args[1]
	if path == "--timed" {
		if len(os.Args) != 3 {
			fmt.Fprintln(os.Stderr, "expected database path after --timed")
			os.Exit(2)
		}
		path = os.Args[2]
	}
	out, err := run(path)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if err = json.NewEncoder(os.Stdout).Encode(out); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
