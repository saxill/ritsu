<p align="center">
  <img src="assets/logo.svg" width="140" alt="Ritsu logo">
</p>

<h1 align="center">Ritsu 律</h1>

<p align="center">
  A compiled language that reads like Python, with web pages, tools and AI agents built in.
</p>

<p align="center">
  <a href="#a-look">A look</a> ·
  <a href="#install">Install</a> ·
  <a href="#commands">Commands</a> ·
  <a href="#speed">Speed</a> ·
  <a href="src/guide.md">Guide</a> ·
  <a href="LICENSE">MIT license</a>
</p>

> Ritsu is young. It works and is tested, but the language can still change.

## A look

```python
group City(name is str, temp is int)

func hottest(cities is list[City]):
    return max(cities, by=.temp)

cities = [City("Delhi", 31), City("Leh", 4)]
print(f"It is hottest in {hottest(cities).name}")
```

**A web page**

```python
page "/hello/{name}":
    return h"<h1>Hello {name}</h1>"

serve on 8080
```

**An agent with a tool** (needs a Claude API key in `ANTHROPIC_API_KEY`)

```python
tool weather(city is str) -> str:
    "Current weather for a city."
    return http.get("https://wttr.in/" + city.replace(" ", "+") + "?format=3")

agent helper:
    "Answer in one or two short sentences."
    model: "claude-opus-5-6"
    tools: [weather]

print(helper.ask("Do I need an umbrella in Delhi?"))
```

**Agents that are ready to use** are built into `ritsu`:

```python
import agents

talk = agents.coder()                  # reads, writes and runs in this folder
print(talk.ask("Make the tests pass"))
print(talk.used, "tokens")
print(agents.researcher.ask("Why do cats purr?"))
```

Their tools (`files`, `shell`, `web`) can go into an agent of your own. Writing a file, running a program and opening a web page ask you first, and files outside the folder or hidden (such as `.env`) can't be reached. A program you agree to run can do anything you can, so read the question.

## What you get

- **One command** builds and runs a program. No setup files.
- **Programs stand alone.** Whoever runs one needs neither Ritsu nor Rust.
- **Other computers:** `--for linux`, `linux-arm` or `windows` builds for them. Mac programs are built on a Mac.
- **Mistakes are explained** in plain words, with the line.
- **A database is built in.** `sqlite.query` and `sqlite.run` use SQLite; values go in `?`, never into the SQL.
- **Tests** live in the same file, run by `ritsu test`.
- **Two syntaxes, one language.** People write `.ri`; AI agents can write the shorter `.ria`.

## Install

### Ready-made download

No Rust needed. Downloads will be on the [releases page](https://github.com/saxill/ritsu/releases). **No release is out yet;** until one is, build from source.

| Computer | File |
|---|---|
| Mac with an Intel chip | `ritsu-mac.tar.gz` |
| Mac with an Apple chip | `ritsu-mac-arm.tar.gz` |
| Linux, x86-64 | `ritsu-linux.tar.gz` |
| Linux, ARM | `ritsu-linux-arm.tar.gz` |
| Windows, x86-64 | `ritsu-windows.zip` |

Unpack it, go into the folder and run `bin/ritsu run examples/hello.ri`. Keep `bin` and `lib` together.

- **Mac:** you still need Apple's command line tools: `xcode-select --install`. The download is not signed by Apple, so if macOS refuses to open it, run `xattr -dr com.apple.quarantine ~/Downloads/ritsu-mac` (`ritsu-mac-arm` on an Apple chip; change the path if you unpacked it elsewhere).
- **Linux:** needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12).
- **Windows:** may warn that the publisher is unknown.

### From source

| On | You need first |
|---|---|
| Mac | [Rust](https://rustup.rs), and Apple's command line tools: `xcode-select --install`. For Linux or Windows programs with `sqlite`, also [Zig](https://ziglang.org/download/) |
| Linux | Rust, clang, [Zig](https://ziglang.org/download/) (for `sqlite`), and `rustup target add x86_64-unknown-linux-musl` (on ARM, `aarch64-unknown-linux-musl`) |
| Windows | Rust, clang, Zig (for `sqlite`), and `rustup target add x86_64-pc-windows-gnu` |

If `zig` is not on your path, set `ZIG` to where it is. Without it, ritsu still builds, but says so when you build a program for that system that uses `sqlite`. If you install Zig later, run `cargo clean` and build again.

Then:

```bash
git clone https://github.com/saxill/ritsu
cd ritsu
cargo build --release
target/release/ritsu run examples/hello.ri
```

To build for another kind of computer, add its Rust target **before** building Ritsu.

## Commands

```text
ritsu run app.ri                   build and run
ritsu test app.ri                  run its tests
ritsu build app.ri                 make the program ./app
ritsu build app.ri --for windows   for another computer
ritsu translate app.ri             the other syntax of the same program
ritsu guide                        the whole language on one page
ritsu guide --short                the short syntax, for AI agents
```

## Speed

Seconds to finish, middle of 5 runs, on one 4-core Intel Mac. Lower is better. Ritsu stops on number overflow, so "Rust + checks" is the like-for-like column.

| Program | Ritsu | Rust | Rust + checks | Go | Python |
|---|---:|---:|---:|---:|---:|
| primes | 0.95 | 0.92 | 0.96 | 0.97 | 16.6 |
| records | 0.51 | 0.84 | 0.78 | 0.89 | 6.5 |
| words (dict) | 0.58 | 0.63 | 0.63 | 0.57 | 1.5 |
| json | 1.29 | 1.05 | 1.06 | 1.42 | 4.7 |
| threads | 1.77 | 1.75 | 1.76 | 1.77 | — |
| collatz | 1.96 | 0.48 | 0.84 | 0.88 | 27.0 |

Collatz is Ritsu's weak spot: `% 2` and `// 2` are not yet turned into the cheap form.

**Building.** Functions are compiled on all cores, and only the ones you changed are compiled again. On the same Mac:

| Program | First build | After editing one function |
|---|---:|---:|
| 800 lines | 0.14 s | 0.14 s |
| 3,000 lines | 0.22 s | 0.18 s |
| 12,000 lines | 0.64 s | 0.37 s |

Set `RITSU_CACHE=off` to build without the cache. To measure running speed yourself: `python3 bench/speed.py target/release/ritsu /tmp/speed` (needs `rustc`, `cargo` and `go`).

## For AI agents

`.ria` files are the same language written shorter. In a test of ten programs they took 8% fewer tokens than Python.

```text
group City name temp:int

hottest cities:[City]
 return max cities by=.temp

cities=[City('Delhi 31) City('Leh 4)]
print f"It is hottest in {hottest(cities).name}"
```

`ritsu translate app.ria` shows it in the long form, and `ritsu translate app.ri` in the short one. `ritsu guide --skill` prints a skill file that teaches it to a coding agent.

## Learn more

- [The guide](src/guide.md) and [the short syntax](src/short.md)
- [Examples](examples)
- [Why it is the way it is](design.md)
- [What changed, and when](UPDATES.md)

## License

[MIT](LICENSE). [SQLite](https://sqlite.org), in `vendor/sqlite`, is in the public domain.
