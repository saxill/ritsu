package main

import (
	"cmp"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"
)

type City struct {
	name string
	temp int
}

func build(n int) []City {
	cities := []City{}
	seed := 7
	for i := 0; i < n; i++ {
		seed = (seed*1103515 + 12345) % 2147483648
		cities = append(cities, City{"city " + strconv.Itoa(i), seed % 1000})
	}
	return cities
}

func total(cities []City) int {
	sum := 0
	for _, c := range cities {
		if c.temp > 500 {
			sum += c.temp + utf8.RuneCountInString(c.name)
		}
	}
	return sum
}

func main() {
	cities := build(1000000)
	sum := 0
	for r := 0; r < 20; r++ {
		sum += total(cities)
	}
	fmt.Println(sum)
	slices.SortStableFunc(cities, func(a, b City) int { return cmp.Compare(a.temp, b.temp) })
	fmt.Println(cities[0].name, cities[len(cities)-1].name)
	nums := []int{}
	for i := 0; i < 5000000; i++ {
		nums = append(nums, i*3%1000)
	}
	seen := 0
	for r := 0; r < 20; r++ {
		for _, n := range nums {
			seen += n
		}
	}
	fmt.Println(seen)
	var text strings.Builder
	for i := 0; i < 2000000; i++ {
		text.WriteString("ab")
	}
	fmt.Println(utf8.RuneCountInString(text.String()))
}
