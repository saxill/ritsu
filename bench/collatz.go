package main

import "fmt"

func steps(n int) int {
	count := 0
	for n != 1 {
		if n%2 == 0 {
			n /= 2
		} else {
			n = 3*n + 1
		}
		count++
	}
	return count
}

func main() {
	total := 0
	for start := 1; start < 3000000; start++ {
		total += steps(start)
	}
	fmt.Println(total)
}
