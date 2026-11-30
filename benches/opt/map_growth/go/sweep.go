package main

import (
	"fmt"
	"os"
	"strconv"
)

func main() {
	cardinality, err := strconv.ParseInt(os.Args[1], 10, 64)
	if err != nil {
		panic(err)
	}
	repetitions, err := strconv.ParseInt(os.Args[2], 10, 64)
	if err != nil {
		panic(err)
	}
	total := int64(0)
	for round := int64(0); round < repetitions; round++ {
		values := make(map[int64]int64)
		for index := int64(0); index < cardinality; index++ {
			values[index] = index % 11
		}

		checksum := int64(0)
		for probe := int64(0); probe < cardinality; probe++ {
			value, ok := values[probe]
			if !ok {
				value = -1
			}
			checksum += value
		}
		total += checksum
	}
	fmt.Println(total)
}
