# Ritsu in one page

Ritsu reads like Python and compiles to a fast program of one file that needs nothing installed. Files end in `.rit`.

    ritsu run app.rit                  build and run
    ritsu build app.rit                make the program ./app
    ritsu build app.rit --for linux    for another computer: mac, mac-arm, linux, linux-arm, windows

Add `--agent` to get mistakes in as few words as possible: `4:11 unknown totl -> total` (line:column).

## Values

```ritsu
name = "Delhi"                  # str, in " or '; \n is a new line
temp = 31                       # int, 64 bits; too big stops the program
price = 2.5                     # float
warm = temp > 20 and not False  # bool: and, or, not
temps = [31, 4, 28]             # list[int]; all items have one type
words is list[str] = []         # an empty list needs its type

print(name, len(name), name[0], name[-1])      # prints Delhi 5 D i
print(7 / 2, 7 // 2, 7 % 2, warm)              # prints 3.5 3 1 True
print("il" in name, 4 in temps, 4 == temps[1]) # prints False True True
print(max(temps), min(2, 5), sort(temps), reverse(temps)) # prints 31 2 [4, 28, 31] [28, 4, 31]

temps.add(9)                    # changes the list; pop() takes the last item off
temps[0] = temps.pop() + 1
print(temps, len(words))         # prints [10, 4, 28] 0

print(" a,b ".trim().split(","), ["x", "y"].join("-")) # prints ["a", "b"] x-y
print("Hi".upper(), "Hi".lower(), "Hi".replace("i", "o"), "Hi".starts_with("H")) # prints HI hi Ho True
```

A variable keeps its type. There is no None, no slice, no dictionary, no class, no import, no f-text and no way to catch an error yet.

## Changing type: `->`

```ritsu
print("n = " + (5 -> str))      # prints n = 5
print(("42" -> int) + 1)        # prints 43
print(2.9 -> int, 3 -> float)   # prints 2 3.0
```

`->` takes everything on its left, so put brackets round it. A value that can't be changed stops the program.

## Lines that decide and repeat

```ritsu
total = 0
for i in range(5):              # also range(2, 5), a list, or a text
    if i == 3:
        break                   # and continue
    elif i % 2 == 0:
        total += i
    else:
        total -= 1
while total < 10:
    total *= 3
print(total)                    # prints 27
```

## Functions and groups

```ritsu
group City(name is str, temp is int)

func hottest(cities is list[City]):        # what it gives back is worked out
    return max(cities, by=.temp)           # also min and sort

func fact(n is int) -> int:                # needed if it calls itself
    if n < 2:
        return 1
    return n * fact(n - 1)

cities = [City("Delhi", 31), City("Leh", 4)]
cities[1].temp = 5
print(hottest(cities).name, cities[1].temp, fact(5)) # prints Delhi 5 120
point = (x = 1, y = 2)                     # a group without a name
print(point.x + point.y)                   # prints 3
```

A function sees only its inputs and what it makes, not the variables outside. It can't change the caller's values; give back the new one instead: `xs = grow(xs)`. `b = a` never ties the two together: changing `b` leaves `a` alone.

## JSON, web and environment

```ritsu
group City(name is str, temp is int)
print([City("Leh", 4)] -> str)             # prints [{"name": "Leh", "temp": 4}]
city = "{\"name\": \"Leh\", \"temp\": 4, \"more\": 1}" -> City
print(city.name)                           # prints Leh
```

```ritsu
headers = ["Accept: text/html"]                    # can be left out
page = http.get("https://example.com", headers)
made = http.post("https://example.com/items", (name = "a", size = 1), headers) # a group is sent as JSON
answer = http.request("PUT", "https://example.com/a", headers, "text")
print(answer.status, answer.body, env("HOME"), len(page), len(made))
```

`get` and `post` stop the program if the site says no (such as 404); `request` leaves that to you.

## Tools for AI apps

A `tool` is a func that starts with a text saying what it does. The names, types and text are what the AI gets to see. `serve` offers tools to AI apps over MCP. It goes last.

```ritsu
tool share(total is float, people is int) -> float:
    "What each person pays when a bill is split."
    return total / people

serve [share]
```

    ritsu build app.rit
    claude mcp add share -- /full/path/to/app

While a program serves, `print` goes to the error output. A tool that fails tells the AI why, and the program goes on.

## Agents

An agent is a Claude model with tools. It uses them as often as it needs to, then answers.

```ritsu
tool weather(city is str) -> str:
    "Current weather for a city."
    return http.get("https://wttr.in/" + city + "?format=3")

agent helper:
    "Answer in one short sentence."
    model: "claude-opus-5-6"
    tools: [weather]

print(helper.ask("Do I need an umbrella in Delhi?"))
cities = helper.ask("Name three rainy cities.") -> list[str]
print(cities[0])
```

The first texts (optional) are what the agent is told before every question. `-> type` makes the model answer in that form: an int, a list, a group. Each `ask` starts fresh and remembers nothing. The key for Claude is read from `ANTHROPIC_API_KEY`; never write it in a program.
