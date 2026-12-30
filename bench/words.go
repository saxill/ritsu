package main

import (
	"fmt"
	"strconv"
)

func main() {
	words := []string{}
	for i := 0; i < 2000000; i++ {
		words = append(words, "w"+strconv.Itoa((i*7919)%50000))
	}
	counts := map[string]int{}
	for round := 0; round < 5; round++ {
		for _, word := range words {
			counts[word]++
		}
	}
	fmt.Println(len(counts), counts["w0"])
}
