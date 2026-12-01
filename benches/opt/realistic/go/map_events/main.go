package main

import "fmt"

func main() {
	counts := make(map[int64]int64)
	for index := int64(0); index < 25000; index++ {
		key := (index * 37) % 512
		counts[key] += index % 11
	}
	var total int64
	for probe := int64(0); probe < 512; probe++ {
		value, ok := counts[probe]
		if !ok {
			value = -1
		}
		total += value
	}
	fmt.Println(total)
}
