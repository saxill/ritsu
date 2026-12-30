package main

import (
	"encoding/json"
	"fmt"
	"reflect"
	"strconv"
)

type City struct {
	Name string   `json:"name"`
	Temp float64  `json:"temp"`
	Tags []string `json:"tags"`
}

func main() {
	cities := []City{}
	for i := 0; i < 300000; i++ {
		cities = append(cities, City{"city " + strconv.Itoa(i), float64(i) / 7, []string{"hot", "dry"}})
	}
	total := 0
	var back []City
	for round := 0; round < 3; round++ {
		text, _ := json.Marshal(cities)
		back = nil
		json.Unmarshal(text, &back)
		total += len(text) + len(back)
	}
	fmt.Println(total > 0, reflect.DeepEqual(back, cities))
}
