package main

import "fmt"

func isPrime(n int) bool {
	if n < 2 {
		return false
	}
	d := 2
	for d*d <= n {
		if n%d == 0 {
			return false
		}
		d++
	}
	return true
}

func fib(n int) int {
	if n < 2 {
		return n
	}
	return fib(n-1) + fib(n-2)
}

func main() {
	count := 0
	for n := 0; n < 3000000; n++ {
		if isPrime(n) {
			count++
		}
	}
	fmt.Println(count)
	fmt.Println(fib(35))
}
