package main

import "fmt"

func warmSample(index int64) int64 {
	return (index*37 + (index*index)%977) % 1000
}

func main() {
	var total int64
	var totalSquares int64
	var high int64
	for index := int64(0); index < 250000; index++ {
		value := warmSample(index)
		total += value
		totalSquares += value * value
		if value >= 900 {
			high++
		}
	}
	mean := total / 250000
	variance := totalSquares/250000 - mean*mean
	fmt.Println(total)
	fmt.Println(variance)
	fmt.Println(high)
}
