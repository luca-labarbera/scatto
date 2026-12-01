package main

import (
	"encoding/json"
	"fmt"
	"os"
)

func main() {
	path := os.Getenv("REALISTIC_INPUT")
	source, err := os.ReadFile(path)
	if err != nil {
		panic(err)
	}
	var document map[string]any
	if err := json.Unmarshal(source, &document); err != nil {
		panic(err)
	}
	fmt.Println(document["service"])
	fmt.Println(int(document["port"].(float64)))
	total := 0
	for i := 0; i < 256; i++ {
		var repeated map[string]any
		if err := json.Unmarshal(source, &repeated); err != nil {
			panic(err)
		}
		rendered, err := json.Marshal(repeated["metadata"])
		if err != nil {
			panic(err)
		}
		total += len([]rune(string(rendered)))
	}
	fmt.Println(total)
}
