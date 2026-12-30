package main

import (
	"fmt"
	"sync"
)

func isPrime(n int) bool {
	if n < 2 {
		return false
	}
	for d := 2; d*d <= n; d++ {
		if n%d == 0 {
			return false
		}
	}
	return true
}

func count(start, end int) int {
	found := 0
	for n := start; n < end; n++ {
		if isPrime(n) {
			found++
		}
	}
	return found
}

func main() {
	var found [64]int
	var wait sync.WaitGroup
	for part := range 64 {
		wait.Add(1)
		go func() {
			defer wait.Done()
			found[part] = count(part*187500, (part+1)*187500)
		}()
	}
	wait.Wait()
	total := 0
	for _, n := range found {
		total += n
	}
	fmt.Println(total)
}
