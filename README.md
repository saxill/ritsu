# Ritsu

A programming language that reads like Python, compiles to fast programs, and has web pages, tools and agents for AI built in.

```
group City(name is str, temp is int)

func hottest(cities is list[City]):
    return max(cities, by=.temp)

cities = [City("Delhi", 31), City("Leh", 4)]
print(f"It is hottest in {hottest(cities).name}")
```

A web page is as short:

```
page "/hello/{name}":
    return h"<h1>Hello {name}</h1>"

serve on 8080
```

AI agents can write the same language in a shorter syntax, in `.rita` files. In a test of ten programs it took 8% fewer tokens than Python:

```
group City name temp:int

hottest cities:[City]
 return max cities by=.temp

cities=[City('Delhi 31) City('Leh 4)]
print f"It is hottest in {hottest(cities).name}"
```

`ritsu translate app.rita` shows it in the long form, and `ritsu translate app.rit` in the short one.

## Start

You need [Rust](https://rustup.rs) to build the compiler. Programs made with Ritsu need nothing.

```bash
cargo build --release
```

```bash
target/release/ritsu run examples/hello.rit
```

## Use

    ritsu run app.rit                  build and run
    ritsu test app.rit                 run its tests
    ritsu build app.rit                make the program ./app
    ritsu build app.rit --for windows  for another computer
    ritsu translate app.rit            the other syntax of the same program
    ritsu guide                        the whole language on one page
    ritsu guide --short                the short syntax, for AI agents

- [The guide](src/guide.md), and [the short syntax](src/short.md)
- [Examples](examples)
- [What changed, and when](UPDATES.md)
- [Why it is the way it is](design.md)
