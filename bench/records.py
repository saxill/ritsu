class City:
    __slots__ = ("name", "temp")
    def __init__(self, name, temp): self.name, self.temp = name, temp
def make(n):
    cities = []; seed = 7
    for i in range(n):
        seed = (seed * 1103515 + 12345) % 2147483648
        cities.append(City("city " + str(i), seed % 1000))
    return cities
def total(cities):
    s = 0
    for city in cities:
        if city.temp > 500: s += city.temp + len(city.name)
    return s
def main():
    cities = make(1000000); s = 0
    for _ in range(20): s += total(cities)
    print(s)
    cities = sorted(cities, key=lambda c: c.temp)
    print(cities[0].name, cities[-1].name)
    nums = []
    for i in range(5000000): nums.append(i * 3 % 1000)
    seen = 0
    for _ in range(20):
        for n in nums: seen += n
    print(seen)
    text = ""
    for i in range(2000000): text += "ab"
    print(len(text))
main()
