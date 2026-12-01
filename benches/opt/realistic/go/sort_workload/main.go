package main

import "fmt"

func insertionSort(values []int64) []int64 {
	for outer := 1; outer < len(values); outer++ {
		key := values[outer]
		inner := outer
		for inner > 0 && values[inner-1] > key {
			values[inner] = values[inner-1]
			inner--
		}
		values[inner] = key
	}
	return values
}

func main() {
	const size = 256
	values := make([]int64, size)
	state := int64(12345)
	for index := 0; index < size; index++ {
		state = (state*1103515245 + 12345) % 2147483647
		values[index] = state % size
	}
	values = insertionSort(values)
	var hash int64
	for _, value := range values {
		hash = (hash*131 + value) % 1000000007
	}
	fmt.Println(hash)
	fmt.Println(values[0])
	fmt.Println(values[len(values)-1])
}
