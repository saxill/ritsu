# Ritsu in one page

Ritsu reads like Python and compiles to one fast file. Files end in `.ri`.

    ritsu run app.ri a b              build and run; "a" and "b" are its args()
    ritsu test app.ri                 run its tests
    ritsu build app.ri                make the program ./app
    ritsu build app.ri --for linux    for another computer: mac, mac-arm, linux, linux-arm, windows

Add `--agent` to get mistakes in as few words as possible: `4:11 unknown totl -> total` (line:column).

Else it is as in Python, or a message says what to write. There is no None, class, lambda, set, tuple or decorator.

## Values

```ritsu
name = "Delhi"                  # str; also 'x', and """ for more lines
temp = 31                       # int, 64 bits; too big stops the program
price = 2.5                     # float
warm = temp > 20 and not False  # bool: and, or, not
temps = [31, 4, 28]             # list[int]; all items have one type
ages = {"bob": 3, "amy": 4}     # dict[str, int]; keys are str or int
words is list[str] = []         # an empty list or dict can say its type

print(7 / 2, 7 // 2, 7 % 2, 2 ** 5, 6 & 3, 1 << 4, 0xff) # prints 3.5 3 1 32 2 16 255
print(f"{name}: {price:.2f} {temp:>5} {temp:05} {1234567:,}") # prints Delhi: 2.50    31 00031 1,234,567
print(sort(temps), sort(temps, reverse=True), reverse(temps)) # prints [4, 28, 31] [31, 28, 4] [28, 4, 31]

temps.add(9)                    # also insert(0, 9) and temps += [9]
temps[0] = temps.pop() + 1      # pop() takes the last one off, pop(0) the first
ages["cat"] = 5                 # also ages.pop("cat")
print(temps, temps.find(28), temps.count(4)) # prints [10, 4, 28] 2 1
print(ages.get("dan", 0), "amy" in ages, ages.keys(), ages.values()) # prints 0 True ["bob", "amy", "cat"] [3, 4, 5]

print(" a,b ".trim().split(","), "a  b".split(), ["x", "y"].join("-")) # prints ["a", "b"] ["a", "b"] x-y
print("Hi".upper(), "Hi".replace("i", "o"), "Hi".starts_with("H"), "Hi".find("i"), "7".is_digit()) # prints HI Ho True 1 True
a, b = 1, 2
a, b = b, a                     # also a, b = pair, for a group or list of two
print(a, "big" if a > 1 else "small", ord("a"), chr(98)) # prints 2 big 97 b
```

Text also has `lower`, `lines`, `ends_with`, `count`, `is_letter`, `is_space`.

## Changing type: `->`

```ritsu
print("n = " + (5 -> str))      # prints n = 5
print(("42" -> int) + 1, 2.9 -> int) # prints 43 2
```

`->` takes everything on its left, so put brackets round it. A value that can't be changed stops the program.

## Lines that decide and repeat

```ritsu
total = 0
for i in range(5):              # also range(2, 5) and range(9, 0, -3)
    if i == 3:
        break                   # and continue
    elif i % 2 == 0:
        total += i
    else: total -= 1
while total < 10: total *= 3
print(total)                    # prints 27
for i, x in ["a", "b"]: print(i, x, end="; ")
for key, value in {"k": 1}: print(key, value) # prints 0 a; 1 b; k 1
```

## Functions and groups

```ritsu
group City(name is str, temp is int = 20)
LIMIT = 30                                 # set once: every function can read it

func hottest(cities is list[City]):        # what it gives back is worked out
    return max(cities, by=.temp)           # also min and sort

func fact(n is int) -> int:                # needed if it calls itself
    return 1 if n < 2 else n * fact(n - 1)

func greet(name is str, loud is bool = False) -> str:
    return name.upper() if loud else name

cities = [City("Delhi", 31), City("Leh")]
cities[1].temp = 5
print(hottest(cities).name, cities[1].temp > LIMIT, fact(5), greet("bo", loud=True)) # prints Delhi False 120 BO
point = (x = 1, y = 2)                     # a group without a name
print(point.x + point.y)                   # prints 3
```

A function sees its inputs, its own names and fixed ones. It can't change the caller's values: `xs = grow(xs)`. `b = a` never ties the two together: changing `b` leaves `a` alone.

`import helpers` reads `helpers.ri` from the same folder. Use what is in it as `helpers.name`.

## When things go wrong, and tests

```ritsu
func half(n is int) -> int:
    if n % 2 == 1: fail(f"{n} is odd")
    return n // 2

try:
    print(half(7))
except why:                     # the text that says what went wrong; or just except:
    print("no:", why)           # prints no: 7 is odd

test "half":                    # only "ritsu test app.ri" runs this
    assert half(4) == 2
```

## Files, time, chance, other programs

```ritsu
file.write("a.txt", "1\n2\n")   # also append, exists, list, delete, make_folder
print(file.read("a.txt").lines(), math.sqrt(16.0), math.floor(2.5)) # prints ["1", "2"] 4.0 2
done = run(["git", "--version"]) # done.status, done.out, done.err
name = input("Name? ") if len(args()) > 5 else env("PATH")
random.seed(1)                  # random.int(1, 6), float(), pick(xs), shuffle(xs)
time.sleep(0.01)                # time.now(), time.text(time.now())
file.delete("a.txt")            # exit(1) ends the program
```

## SQLite

```ritsu
sqlite.run("a.db", "create table if not exists c(name text unique, temp int)")
sqlite.run("a.db", "insert or replace into c values (?, ?)", ["Leh", "4"])
print(sqlite.query("a.db", "select * from c")) # prints [{"name":"Leh","temp":4}]
```

Values go in `?` as text (in sums, `cast(? as int)`). Add `-> list[City]`. All or nothing: `sqlite.together(file, [sql, sql], [values, values])`.

## Work at the same time

```ritsu
func slow(n is int) -> int:
    time.sleep(0.01)
    return n * n

parallel:                       # each line runs at the same time as the others
    a = slow(2)
    b = slow(3)
squares is list[int] = []
parallel for n in range(4):     # rounds can add to outside names: add, += and d[key] =
    squares.add(slow(n))
print(a, b, squares)            # prints 4 9 [0, 1, 4, 9]
```

## JSON and the web

```ritsu
group City(name is str, temp is int)
print([City("Leh", 4)] -> str)             # prints [{"name": "Leh", "temp": 4}]
city = '{"name": "Leh", "temp": 4, "more": 1}' -> City
print(city.name)                           # prints Leh
```

```ritsu
headers = ["Accept: text/html"]                    # can be left out
page = http.get("https://example.com", headers)
made = http.post("https://example.com/items", (name = "a", size = 1), headers) # a group is sent as JSON
answer = http.request("PUT", "https://example.com/a", headers, "text")
print(answer.status, answer.body, len(page), len(made))
```

`get` and `post` stop the program on 404 and the like; `request` doesn't.

## Tools for AI apps

A `tool` is a func that starts with a text saying what it does; the AI sees that, the names and types. `serve` (last) offers tools over MCP.

```ritsu
tool share(total is float, people is int) -> float:
    "What each person pays when a bill is split."
    return total / people

serve [share]
```

    ritsu build app.ri
    claude mcp add share -- /full/path/to/app

While serving, `print` goes to the error output. A failed tool tells the AI why.

## Agents

An agent is a Claude model that uses tools until it can answer.

```ritsu
tool weather(city is str) -> str:
    "Current weather for a city."
    return http.get("https://wttr.in/" + city + "?format=3")

agent helper:
    "Answer in one short sentence."
    model: "claude-opus-5-6"
    tools: [weather]

print(helper.ask("Do I need an umbrella in Delhi?"))
print(helper.ask("Name three rainy cities.") -> list[str])

talk = helper()                            # helper.ask starts fresh; a talk remembers
talk.ask("I am Mia.")
print(talk.ask("Who am I?"), talk.used)    # used: its tokens so far
file.write("talk.json", (talk -> str))     # keep it for later
talk = file.read("talk.json") -> helper
```

Texts first are instructions. `-> type` sets the answer's form. The key comes from `ANTHROPIC_API_KEY`; never write it in a program.

Ready-made agents and tools:

```ritsu
import agents       # agents.coder, agents.researcher
import files, shell, web   # files.look, find, read, edit, write; shell.start; web.search, article, get

agent helper:
    model: "claude-opus-5-6"
    rounds: 20      # most times the model is asked
    tokens: 100000  # no new step past this
    tools: [files.read]
```

`files` stays in the starting folder. Changing, running and opening pages ask first: `approval.given(question)`.

`import db`: `db.put(file, key, text)`, `get`, `keys`, `remove`. `ritsu library files` copies one here.

## Web pages

```ritsu
NOTES = "notes.txt"

page "/":                                  # also post, put, patch and delete
    lines = file.read(NOTES).lines() if file.exists(NOTES) else []
    return h"""
        <h1>Notes</h1>
        {[h"<p>{line}</p>" for line in lines]}
        <form method="post" action="/notes"><input name="text"></form>
        """

post "/notes"(text is str):                # inputs come from a form, JSON or ?text=...
    file.append(NOTES, text + "\n")
    http.redirect("/")

page "/hello/{name}/{times is int}":       # or {path...} for all the rest
    if times > 9:
        http.stop(400, "Too often.")
    return f"hello {name} " * times        # text; a group or list goes out as JSON

page "/files/{path...}":
    http.file("public", path)

serve on 8080
```

`h"..."` is HTML: values are shown, never run. Write `{{` for `{`.

`serve on "0.0.0.0:8080"` lets other computers in.

Pages also have `http.cookie(name)`, `header(name)`, `body()`, `set_cookie(name, value, days)`, `set_header(name, value)` and `set_status(201)`.
