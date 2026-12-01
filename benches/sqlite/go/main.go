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

const pointReadSQL = "SELECT amount FROM bench_rows WHERE id = ? AND kind = ?"

func run(path string, includeCompileOptions, scalarRead, cached bool) (report, error) {
	dsn := path
	if scalarRead {
		dsn = "file:" + path + "?mode=ro"
	}
	db, err := sql.Open("sqlite3", dsn)
	if err != nil {
		return report{}, err
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	var out report
	if err = db.QueryRow("SELECT sqlite_version(), sqlite_source_id()").Scan(&out.SQLiteVersion, &out.SQLiteSourceID); err != nil {
		return out, err
	}
	if includeCompileOptions {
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
	if scalarRead {
		var pointStatement *sql.Stmt
		if cached {
			pointStatement, err = db.Prepare(pointReadSQL)
			if err != nil {
				return out, err
			}
			defer pointStatement.Close()
		}
		for i := int64(0); i < reads; i++ {
			id := (i*7919)%10000 + 1
			var value int64
			if cached {
				err = pointStatement.QueryRow(id, id%17).Scan(&value)
			} else {
				err = db.QueryRow(pointReadSQL, id, id%17).Scan(&value)
			}
			if err != nil {
				return out, err
			}
			out.ReadChecksum += value
		}
		return out, nil
	}
	for i := int64(0); i < reads; i++ {
		id := (i*7919)%10000 + 1
		var value int64
		if err = db.QueryRow(pointReadSQL, id, id%17).Scan(&value); err != nil {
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
	includeCompileOptions, scalarRead, cached := true, false, false
	path := ""
	for _, argument := range os.Args[1:] {
		switch argument {
		case "--timed":
			includeCompileOptions = false
		case "--scalar-read":
			scalarRead = true
		case "--cached":
			cached = true
		default:
			path = argument
		}
	}
	if path == "" {
		fmt.Fprintln(os.Stderr, "expected database path")
		os.Exit(2)
	}
	out, err := run(path, includeCompileOptions, scalarRead, cached)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if err = json.NewEncoder(os.Stdout).Encode(out); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
