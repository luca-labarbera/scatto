package main

import "fmt"

func main() {
	values := make(map[int]int)
	for index := 0; index < 4000; index++ {
		values[index] = index % 11
	}

	checksum := 0
	for probe := 0; probe < 4000; probe++ {
		value, ok := values[probe]
		if !ok {
			value = -1
		}
		checksum += value
	}
	fmt.Println(checksum)
}
