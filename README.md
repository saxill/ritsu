# Ritsu

A programming language that reads like Python, compiles to fast programs, and has tools and agents for AI built in.

```
group City(name is str, temp is int)

func hottest(cities is list[City]):
    return max(cities, by=.temp)

cities = [City("Delhi", 31), City("Leh", 4)]
print(f"It is hottest in {hottest(cities).name}")
```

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
    ritsu guide                        the whole language on one page

- [The guide](src/guide.md)
- [Examples](examples)
- [What changed, and when](UPDATES.md)
- [Why it is the way it is](design.md)
