package main

import (
	"fmt"
	"os"
	"unicode/utf8"
)

func checksum(line string) int64 {
	var total int64
	cursor := 0
	for _, value := range line {
		if value != 0 {
			total += int64(cursor + 1)
		}
		cursor += utf8.RuneLen(value)
	}
	return total
}

func main() {
	path := os.Getenv("REALISTIC_INPUT")
	source, err := os.ReadFile(path)
	if err != nil {
		panic(err)
	}
	combined := string(source)
	var total int64
	for offset := 0; offset < 2048; offset += 64 {
		total += checksum(combined[offset : offset+64])
	}
	fmt.Println(total)
	fmt.Println(utf8.RuneCountInString(combined))
}
