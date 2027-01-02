# Ritsu updates

Newest first. Every change to the language gets a line here.

## 2027-01-02: SQLite

- `sqlite.query`, `sqlite.run` and `sqlite.together` work on SQLite databases. SQLite 3.55.0 is built into the program, so nothing needs installing. Only programs that use it carry it.
- Values go in `?` and are never read as SQL. They are sent as text, which a column turns into its own type; elsewhere (`count(*) > ?`, `n + 0 > ?`) write `cast(? as int)`, or the comparison is silently wrong. A column called `bool` reads back as a bool. For an empty value, `nullif(?, '')`.
- `sqlite.query` only reads, and gives the rows as JSON. `sqlite.together` does several statements as one, or none.
- Building ritsu for Linux or Windows programs now needs Zig (`ZIG` says where it is).
- Fixed: a program stopped for taking too long could run one more line first.

## 2027-01-01: Libraries for AI agents

- Five libraries are inside `ritsu`: `import agents`, `files`, `shell`, `web` or `approval`. A file of your own with the same name is used instead.
- `agents.coder` works in the folder you start it in. `agents.researcher` reads Wikipedia and web pages.
- `files` can't reach outside that folder or anything hidden. `files.write`, `shell.start` and `web.get` ask first, and only a number shown in the question agrees.
- `rounds: 20` in an agent limits how often the model is asked. `talk.used` counts the tokens a conversation used.
- Fixed: an empty text from the model broke every later question in a conversation.
- Before release, review agents tried to break the libraries. Fixed: long lines could push a command off the screen; writing through a link asked about the wrong file; web redirects went to other sites without asking; a question in parallel work could be invisible; long lines were cut without saying; a pipe or a huge file could hang the program.
- New: `file.size(path)` (-1 for what is not an ordinary file) and `http.once(url, headers)` (one request, which gives `status`, `body` and `location` and follows nothing).
- `visible()` now also shows the blank Braille letter as a number.
- `serve` now refuses, when building, a tool that would have to ask a person (`files.write`, `shell.start`, `web.get`, or anything that comes to one of them).
- After a code review: `files.write` puts a new file in place of the name, so a hard link elsewhere keeps its text; zeros before a port no longer push the site out of `web.get`'s question; `n` refuses while paging through a long question; a `<` inside quotes in a tag no longer leaks into page text; `web.get` stops reading at 2 MB; `shell.start` stops a program after 10 minutes, keeps only the end of its output while reading, and marks errors with `errors:`.
- Added `files.find` (search the folder), `files.edit` (change one piece of a file, asks first), `tokens: N` for an agent (gives up once one question has taken that many), `import db` (names and texts in a JSON file) and `ritsu library [name]` (copy a library out to change it; the other libraries use your copy if your program imports it, and you are warned if it does not).
- `files.edit` and `files.write` write nothing if the file changed while you were asked, and say when line endings change. Replaced files keep their group.
- Review agents then tried to break these fixes. Also fixed: brackets in a host name could hide the site; `file.replace` could replace a file you may not write, and wrote the new one where others could read it; `run` with a limit waited for programs left running and could crash on a huge limit; `<!...>` in a page could hide text; a question before `serve` was not refused.
- Known: when `run` stops a program, one that it had already cut loose (its parent gone) keeps running.
- New: `file.replace(path, text)`, `run(command, input, seconds, keep)` (a time limit, and how many bytes of the end of the output to keep) and `http.once(url, headers, most)`, whose answer also says `cut`.

## 2027-01-01: Ready-made downloads, no Rust needed

- `scripts/package.py` makes one download per kind of computer: `ritsu`, Rust's linker and what it needs, the examples, and the licences of everything inside (`rustls` and `ring` too).
- A downloaded `ritsu` uses the linker beside it, also when started through a shortcut.
- `tests/package.py` unpacks a download where Rust can't be reached, runs examples and builds for other systems.
- `.github/workflows/downloads.yml` makes and tries all five on GitHub. Pushing a version tag also makes a draft release, hidden until published by hand. Nothing has been released.
- On a Mac, programs are still linked by Apple's clang: `xcode-select --install`.
- On GitHub all five build, and Linux, Linux ARM and Windows run without Rust. The two Mac tries failed in the check itself, which could still reach Rust's tools (GitHub installs them with Homebrew). The check is fixed, and all five downloads now pass on GitHub.
- Fixed: a program built for Windows now comes out the same every time. The link time was stamped into it, which failed a test on GitHub's Windows machine.
- Each download carries the licence notices for the linker and LLVM. **Still missing, needed before any release:** musl's own notice file and xxHash's.
- The Linux downloads are made in an Ubuntu 22.04 container, so they keep working after GitHub drops its 22.04 machines in April 2027.
- The repository is public now.

## 2026-12-30: Ready to be a public repository

- MIT license, a logo (`assets/logo.svg`) and a new README.
- The HTTPS test now makes its own certificates each time it runs (with the `openssl` command), so no private key is kept in the repository. The old throwaway `localhost` key was taken out of the history too.
- The random web-page test no longer counts it as a failure when Windows runs out of ports.

## 2026-12-30: Faster rebuilds: all cores, and only what changed

- Functions are turned into machine code on all cores at once. `RITSU_JOBS` sets how many.
- Machine code is kept per function, so a rebuild only makes what changed. It is stored in the system's cache folder; `RITSU_CACHE` names another folder, or `off`. `RITSU_BUILD_REPORT=1` says how many were made and reused.
- Line numbers for error messages moved into a small table, so adding a line near the top does not remake everything below it. This costs about 15% on one core with no cache; finished programs run as fast as before.
- On a Mac the same program now gives the same file every time.

Seconds for a whole build, middle of 5, 4-core Intel Mac:

| lines | before | first build | after editing one function |
|---|---|---|---|
| 38 | 0.098 | 0.105 | 0.102 |
| 782 | 0.152 | 0.144 | 0.135 |
| 3122 | 0.340 | 0.221 | 0.181 |
| 12482 | 1.047 | 0.640 | 0.372 |

## 2026-12-30: Running speed measured against Rust, Go and Python

`bench/speed.py` runs six programs in each language and checks they print the same. Seconds, middle of 5 runs, one Intel Mac (4 cores):

| program | Ritsu | Rust release | Rust with overflow checks | Go | Python |
|---|---|---|---|---|---|
| primes | 0.95 | 0.92 | 0.96 | 0.97 | 16.6 |
| records | 0.51 | 0.84 | 0.78 | 0.89 | 6.5 |
| words (dict) | 0.58 | 0.63 | 0.63 | 0.57 | 1.5 |
| json | 1.29 | 1.05 | 1.06 | 1.42 | 4.7 |
| threads | 1.77 | 1.75 | 1.76 | 1.77 | not written |
| collatz | 1.96 | 0.48 | 0.84 | 0.88 | 27.0 |

- Ritsu always stops on number overflow, so "Rust with overflow checks" is the like-for-like column.
- collatz is slow because of `% 2` and `// 2`: written with `&` and `>>` it takes 0.88s. Not fixed yet.
- The records win comes from how Ritsu makes and frees memory, not from faster machine code.
- `bench/parts.py` now times Go too. Its "grow text" test was unfair to Rust (it hid the text from Rust's optimizer on every step). Fixed: Rust 0.08s, Ritsu 0.12s.
- The JSON test needs serde's `float_roundtrip`, without which Rust reads some decimals back slightly wrong.

## 2026-12-30: Agent files end in .ria

- The short syntax for AI agents is now `.ria`, not `.ra`, which is also the ending of old RealAudio files. Files ending `.ra` are refused.

## 2026-12-30: New file endings

- Programs now end in `.ri`, and the short syntax for AI agents in `.ra`. They were `.rit` and `.rita`; the entries below use the old names.
- `import helpers` looks for `helpers.ri` or `helpers.ra`. Old `.rit` and `.rita` files are refused: rename them.

## 2026-12-30: Token saving measured: 8%, short of the 30% aim

Ten programs, each in Python and in the short syntax, both printing the same output. A tester who only had Ritsu's guide wrote them. Tokens as counted by `claude-opus-5-6`:

- All ten: Python 2,979, Ritsu 2,736, which is **8.2% fewer**. Without blank lines it is the same.
- One by one: from 23.3% fewer to 63% more. The worst is a word count, where Ritsu has no ready-made counter or `strip`.
- The short syntax has 20% fewer characters than the Python, so characters are no guide to tokens.
- Ritsu should not be advertised as saving tokens. The test programs and the counting script are not in the repository yet.

## 2026-12-30: A short syntax for AI agents

```
half n:int -> int
 if n%2==1: fail f"{n} is odd"
 n//2
```

- **Two syntaxes, one language.** `.rit` files are for people, `.rita` files are a shorter form for AI agents. `ritsu run`, `test` and `build` take both.
- **`ritsu translate app.rita`** prints the long form, and `ritsu translate app.rit` the short one. `-o file` writes it. It is checked each time: the result must read back as the same program.
- A file may `import` one written in the other syntax. If both forms of a file are there and differ, you are told.
- What could be read two ways is refused with a message, such as `print x -1`.
- **`ritsu guide --short`** is one page on the short syntax, for agents. `ritsu guide --skill` holds both pages.
- Fixed: a test called what a function is called, such as `test "add":` beside `func add`, stopped the build.

## 2026-12-30: Web pages, and agents that remember

```
page "/":
    return h"<h1>Hello</h1><p>It is {time.text(time.now())}.</p>"

post "/ask"(text is str, talk is helper = helper()):
    return h"<p>{talk.ask(text)}</p>"

serve on 8080
```

**Web pages**
- **`page "/hello/{name}":`** answers a visitor. `post`, `put`, `patch` and `delete` do the same for forms and apps. `{id is int}` only fits a number, `{path...}` takes the rest of the address.
- **Inputs** in brackets come from the address (`?q=...`), a form or JSON, and are checked before the page runs. A visitor who sends something wrong is told what: `age is "many", not a whole number`.
- **What a page gives back:** text, `h"..."` for a web page, or any group, list or number as JSON.
- **`h"<p>{name}</p>"`** is a piece of a page (type `html`). Values in it are shown and never run, so a visitor can't put a script in your page. Where that can't be made safe, such as inside `<script>`, the program does not build, and the message says what to do instead.
- **`http.stop(404, "why")`**, `http.redirect(url)` and `http.file(folder, name)` end a page early. `http.cookie`, `header` and `body` read what the visitor sent; `http.set_cookie`, `set_header` and `set_status` add to the answer.
- **`serve on 8080`** opens the pages to this computer only. `serve on "0.0.0.0:8080"` opens them to others.
- **Many visitors at once,** without surprises: pages that change files take turns, all others run at the same time.
- **A page that fails** gives its visitor status 500 and tells you the line. The program goes on.
- Forms sent from other sites are refused, so another site can't act for your visitor.

**Agents**
- **`talk = helper()`** starts a conversation that remembers what was said: `talk.ask("I am Mia.")`, then `talk.ask("Who am I?")`. It is a plain value: copy it to try two ways on, put it in a list or group, save it with `(talk -> str)` and load it with `(text -> helper)`.
- `helper.ask("...")` still starts fresh each time.

**Examples of pages:** [a to-do list in a browser](examples/web_todo.rit) and [a chat with Claude](examples/web_chat.rit).

**Examples of agents**
- [agent_inbox.rit](examples/agent_inbox.rit) sorts messages from customers and drafts the answers, all at the same time. It looks orders up with a tool.
- [agent_coder.rit](examples/agent_coder.rit) is a small coding agent for the folder you are in. It asks before it writes a file or runs a program.
- [agent_team.rit](examples/agent_team.rit) is a team: a lead splits a question up, researchers read Wikipedia at the same time, and an editor sends the report back if it does not hold up.

**Also new:** `-> html` for a func that makes a piece of a page, and about 60 messages for mistakes with pages, such as `write {id} instead of :id`.

## 2026-12-30: The missing half of the language

```
import helpers

group Task(text is str, done is bool = False)
FILE = "todo.json"

try:
    tasks = file.read(FILE) -> list[Task]
except why:
    print("starting fresh:", why)
    tasks = [Task("sleep")]

left = [t.text for t in tasks if not t.done]
print(f"{len(left)} of {len(tasks)} to do")

parallel:
    a = http.get("https://example.com/a")
    b = http.get("https://example.com/b")
```

**Values**
- **Dictionaries:** `ages = {"bob": 3}`, `ages["amy"] = 4`, `"bob" in ages`, `ages.get("dan", 0)`, `keys`, `values`, `pop`. Keys are str or int and stay in the order they were added. A key that isn't there stops the program with its name.
- **Parts:** `xs[1:3]`, `name[:2]`, `name[::-1]`. A part is always a new value.
- **Text with values in it:** `f"{name}: {price:.2f}"`, with widths, zeros, commas and percent.
- **Long texts** in `"""`. The indentation that all lines share is left out.
- **Shorter lists:** `[x * 2 for x in xs if x > 1]`, and the same for dictionaries.
- **More for lists and text:** `insert`, `pop(i)`, `find`, `count`, `xs + ys`, `[0] * 10`, `sort(xs, reverse=True)`, `lines`, `split()`, `is_digit`, `is_letter`, `is_space`, `ord`, `chr`.
- **Numbers:** `**`, `0xff`, `1_000`, `round`, `abs`, `sum`, `max(a, b, c)`, and bits with `& | ^ ~ << >>`. A shift that gets too big stops the program, like all int maths.

**Lines**
- `a, b = b, a`, `a, b = pair`, `for i, x in xs`, `for key, value in ages`, `for a, b, c in rows`, `range(10, 0, -1)`, `x if ok else y`, `0 < x < 10`, `if done: break`, `pass`.
- **Inputs with a usual value:** `func greet(name is str, loud is bool = False)`, called as `greet("bo", loud=True)`. Groups can have them too, and JSON that leaves them out gets them.
- **Fixed values:** a name set once at the top, like `LIMIT = 10`, can be read in every function.

**When things go wrong**
- **`try:` / `except why:`** catches anything that would stop the program, also inside functions. `why` is the message. `fail("...")` stops with your own message.
- **Tests:** `test "name":` with `assert`, run by `ritsu test app.rit`. A failed assert shows both sides.

**The computer**
- `file.read`, `write`, `append`, `exists`, `list`, `delete`, `make_folder`; `input`, `args`, `run([...])`, `exit`; `math`, `random` and `time`.

**More than one thing at once**
- **`parallel:`** runs each line under it at the same time. **`parallel for`** does it for the rounds of a loop. Rounds can only add to what is outside (`xs.add(x)`, `total += n`, `d[key] = x`), so they can't disturb each other, and the result is the same every time. On this 4-core Mac, counting primes got 3.7 times faster.

**More than one file**
- `import helpers` reads `helpers.rit` from the same folder. Its names are used as `helpers.name`.

**Messages**
- About 60 habits from Python, JavaScript and others now get an answer that says what to write in Ritsu: `sorted` to `sort`, `None`, `lambda`, `switch`, `===`, `//` notes, `import json`, curly quotes, invisible characters.

**Fixed**
- Positions inside positions, `a[b[c[d]]]`, took twice as long to build for each level. 100 levels now take 0.1s.
- Very deep code (thousands of brackets or `elif` in a row) crashed the compiler.
- Files with Windows' invisible mark at the start were refused.

**Speed.** Nothing got slower. Against Rust (`-O`, overflow checks on), measured on battery:

| | Ritsu | Rust | Python |
|---|---|---|---|
| Primes and Fibonacci | 1.41s | 1.41s | |
| A million records, sorting, text | 0.58s | 0.97s | |
| 3 million counts in a dict, by text | 0.30s | 0.64s | 1.97s |
| 5 million numbers put in a dict | 0.11s | 0.14s | 1.04s |

Rust's own dictionary mixes its keys more carefully, which takes time. Ritsu mixes them quickly, starting from a different random number in each program run.

**Choices I made; say so if you want one changed**
- A dictionary's `get` always needs the value to use if the key isn't there, because there is no None.
- `round(x)` gives an int. `**` between ints stays an int.
- `except` can't choose between kinds of errors; it gets the message. There is no `finally`.
- Running out of memory, going too deep into functions, and `exit()` can't be caught.
- In a program of several files, only the main one has loose lines. The others hold funcs, groups, tools, agents, tests and fixed values.

**Not there yet:** classes, sets, `lambda`, groups that hold functions, talking to databases, being a web server, a package manager, colours in an editor. A real question to Claude is still untested, because it needs your key.

**Checked:** random programs, compared with Python line by line, on this Mac and on Linux, Linux on ARM, Windows and Mac machines at GitHub. New examples: `examples/todo.rit`, and eight larger programs in `tests/programs`, such as a sudoku solver and a small language.

## 2026-12-30: Milestone 5: tools, agents and the guide

```
tool weather(city is str) -> str:
    "Current weather for a city."
    return http.get("https://wttr.in/" + city + "?format=3")

agent helper:
    "Answer in one short sentence."
    model: "claude-opus-5-6"
    tools: [weather]

print(helper.ask("Do I need an umbrella in Delhi?"))
```

- **`tool`** is a func that AI models can use. Its first line says what it does, and Ritsu tells the model the rest: names, types, which inputs are needed. It is still an ordinary func too.
- **`serve [weather]`** offers tools to AI apps such as Claude Code, over MCP. The program is one file that needs nothing installed. `print` goes to the error output, so it can't disturb the app.
- **`agent`** is a Claude model with tools. `ask` lets it use them until it has an answer. The key is read from `ANTHROPIC_API_KEY`.
- **`helper.ask("...") -> City`** gets the answer as a group, a list, a number or a bool.
- **A tool that fails** doesn't end the program. The model is told why and can try again.
- **`ritsu guide`** prints the whole language on one page, offline. `ritsu guide --skill` prints it as a skill file for coding agents. Every program in the guide is built and run by the tests.
- New examples: `examples/tools.rit` and `examples/agent.rit`.
- **Good to know:** each `ask` starts fresh. It stops after 50 rounds of tools. If Claude's safety check declines a question, Claude may let another of its models answer.
- Fixed: JSON with an unescaped new line, tab or other control character inside a text is now refused, as the standard says. A tool server could send one back and confuse the AI app.
- Fixed: programs built on a newer Mac for Linux could not use the web. Apple's tool for packing the parts dropped the encryption code; Ritsu now packs them itself.
- **Checked** against a pretend model server and a pretend AI app, and connected to the real Claude Code. Not yet tried with a real model, which needs a key.

## 2026-12-30: Fixed: some programs took forever to build

- Lines that add a number to itself, like `n = n + n`, made the new optimizer remember the same fact twice, then four times, and so on. 24 such lines took 6 seconds to build and 60 never finished. Now any number of them builds in the usual 0.1s.
- Fixed: a number that only grows could get too big for the optimizer itself. Programs were not affected.
- **Checked:** about 57,000 runs of random programs gave the same results as Ritsu without the optimizer. Four new tests, two of which fail on the old version.

## 2026-12-30: Ritsu's own optimizer

Part of the compiler (`src/opt.rs`). Nothing to install or switch on, and building still takes 0.11s.

- **Leaves out checks that can't fail.** It works out the smallest and largest value of each number, and which lists it is below the length of. In `for i in range(len(xs))`, `xs[i]` needs no check unless something in the loop makes `xs` shorter. A check that might fail always stays.
- **Tighter loops.** Loops test once each time round, and very small ones do four steps at a time.
- **Small functions are put where they are called.** Cranelift does the pasting; Ritsu decides which.
- **Adding a short text** that is written in the program no longer calls the runtime.

Time against Rust (`-O`, overflow checks on). Below 1.0 means Ritsu is faster.

| | Yesterday | After the first round | Now |
|---|---|---|---|
| A million records, sorting, text | 1.55x | 0.69x | **0.60x** |
| Primes and Fibonacci | 1.95x | 1.03x | **1.00x** |
| Positions, `xs[i]` | 5.11x | 4.32x | **1.14x** |
| Reading a list | 1.57x | 1.51x | **0.90x** |
| Growing a text | 1.91x | 1.42x | **0.54x** |
| Small functions | not measured | not measured | **0.97x** |

- These are small programs, on one Mac. Much of the lead over Rust comes from reusing memory, which Rust can also do with an add-on.
- **Checked:** a new stress test, `tests/fuzz/numbers.py`, makes programs full of positions, loops and big numbers that often go wrong on purpose. 4,860 of them did exactly what Python does, stopping at the same line. Breaking the optimizer on purpose in three ways was caught each time.

## 2026-12-30: Faster programs

Measured on this Mac against Rust (`-O`, overflow checks on). Below 1.0 means Ritsu is faster.

| | Before | Now |
|---|---|---|
| A million records, sorting, text (`bench/records`) | 1.55x | **0.69x** |
| Primes and Fibonacci (`bench/primes`) | 1.95x | **1.03x** |

By kind of work (`bench/parts.py`):

| | Before | Now |
|---|---|---|
| Remainder `%` | 2.11x | 1.04x |
| Function calls | 0.97x | 0.96x |
| Floats | 1.08x | 0.99x |
| Making records | 1.57x | 0.36x |
| Reading records | 1.22x | 1.04x |
| Sorting | 2.19x | 0.76x |
| Adding to a list | 1.32x | 0.99x |
| Reading a list | 1.57x | 1.51x |
| Positions, `xs[i]` | 5.11x | 4.32x |
| Growing a text | 1.91x | 1.42x |

- `%` and `//` divided twice; now once.
- Small pieces of memory are kept and used again, as Blood does. This is why records and sorting beat Rust, which asks the system each time unless told otherwise.
- `xs[i]` and `xs.add` do less work each time.
- JSON: 1.74s, was 2.49s (Python 5.89s).
- What is left needs a stronger machine code generator, such as LLVM.
- Fixed: the smallest int `% -1` stopped the program; it is 0.
- Found by the random programs while doing this, and fixed: joining two empty texts crashed.
- Fixed: reusing memory made programs crash on Windows when Ritsu was built with the newest Rust. Windows was told the wrong size for the memory that each thread has of its own. A test now checks this on every system.

## 2026-12-29: Milestone 4, web requests and JSON

**Web requests**

- `http.get(url)` gives the page as text. `http.post(url, body)` sends text, or a group or list as JSON.
- Both take headers as a last input: `http.get(url, ["X-Key: " + env("MY_KEY")])`.
- `http.request("DELETE", url, headers, body)` gives back `(status, body)` and does not stop on a refusal. Status 0 means the site could not be reached, and `body` says why.
- `http.get` and `http.post` stop the program with the reason if the site can't be reached or refuses.
- `env("NAME")` reads a setting of the computer, such as an API key, or gives `""`.
- https is checked against Mozilla's list of trusted certificates. A site that can't be trusted is refused. Keys in headers are never passed on when a site sends the request to another site.
- Proxy settings of the computer are used.

**JSON, with the same `->`**

- `city -> str` turns a group or list into JSON.
- `page -> City` or `page -> (name is str, temp is int)` turns JSON into a group. Anything you did not ask for is ignored. Anything missing or of the wrong kind stops the program and says where, such as `[0].temp is text, not an int`.

**Checked**

- Passes on Linux (Intel and ARM), Windows and an Apple Silicon Mac, and programs built on a Mac run on Linux and Windows.
- 10 web tests against small servers inside the test, and live weather from two real websites (`examples/weather.rit`).
- 8,000 damaged JSON texts: Ritsu and Python agree on every one. The test is `tests/fuzz/json_fuzz.py`.

**Speed on this Mac, against Python 3.15**

- Writing and reading 300,000 groups as JSON, three times: Ritsu 2.49s, Python 5.89s (`bench/json`).
- A program that loads one https page (example.com, middle of 9 tries): Ritsu 49 ms, Python 208 ms. Most of the difference is Python starting up.

**Good to know**

- Building still takes about 0.1s. A program that uses the web is about 1.8 MB, others are about 0.5 MB.
- The encryption is not ours: it is `rustls` and `ring`, which many projects use. Their licences have to be included when Ritsu is published.

**Not there yet**

- JSON names that can't be Ritsu names, such as `"feels-like"`, and values that are sometimes `null`.
- Catching an error and carrying on, other than with `http.request`.

## 2026-12-29: Milestone 3, clear error messages

- **Suggestions:** a misspelled name, function, field, type or method gets "Did you mean ...?".
- **All mistakes at once:** up to 10, in order. A mistake that only follows from an earlier one is not reported.
- **The exact word is marked** with `^^^^`, not just its first letter.
- **Habits from other languages** get the Ritsu way: `class`, `import`, `let`, `&&`, `!`, `x++`, `else if`, `true`, `None`, `.length`, `.sort()`, `f"..."`, `{...}`, `pass`, `try`, `lambda` and more.
- **`--agent`** on `build` and `run` prints a short form for AI agents, such as `2:9 unknown totl -> total`. In two examples it was 65% and 71% shorter.
- **`ritsu run` shows the line** where a program stopped.
- **Warnings for lost work.** The program still builds.
  - A function changes its input but never gives it back.
  - `sort(xs)` or `add_one(xs)` on its own line, with the result thrown away.
  - A line that does nothing, such as `x == 5`.
- **Checked:** 5,000 working programs damaged at random. The compiler explained or built every one, without crashing. The test is `tests/fuzz/typos.py`.
- Passes on Linux (Intel and ARM), Windows and an Apple Silicon Mac.
- Added a starter program, `examples/hello.rit`.

## 2026-12-29: Programs for other computers

- `ritsu build app.rit --for linux` and `--for windows` make programs for those systems from this Mac, in about 0.1s. Each is one file that needs nothing else installed.
- Names: `mac`, `mac-arm` (Apple Silicon), `linux`, `linux-arm`, `windows`. The two `arm` ones need extra Rust parts that are not installed here yet.
- Programs no longer depend on this Mac's own processor or macOS version. Until now they only ran on macOS 26 or newer; now they are marked for macOS 10.13 and up, on any Intel Mac.
- Tested on real machines through GitHub: Linux (Intel and ARM), Windows, and an Apple Silicon Mac. Every test passes on all of them, and thousands of random programs matched Python on each.
- Fixed on the way: Windows programs did not link with newer versions of Rust.
- The code is in a private repository, github.com/saxill/ritsu. The tests run there on every upload.

## 2026-12-29: `define` became `group`, and quick groups

- `group City(name is str, temp is int)` replaces `define`. Writing `define` or `class` gets an error that shows `group`.
- Quick groups need no setup: `city = (name = "Delhi", temp = 31)`, then `city.temp`. They print, compare, sort and copy like named ones.
- A quick group works where a named one is wanted, if it has the same values. The order does not matter when you write it on the spot.
- A function can give back several values: `return (low = 1, high = 9)`.
- `group` and `define` can still be used as ordinary names.
- Checked with 2,160 more random programs against Python, with quick groups included.

## 2026-12-29: Milestone 2, text, lists, your own types, `for` and memory

**New in the language**

- Text: join with `+`, `len`, letters by position, `in`, `<`, `upper`, `lower`, `trim`, `split`, `replace`, `starts_with`, `ends_with`. `(5 -> str)` and `("5" -> int)` convert.
- Lists: `[1, 2]`, `add`, `pop`, `xs[0]`, `xs[-1]`, `xs[0] = 5`, `in`, `len`, `join`, `sort`, `reverse`, `max`, `min`, with `by=.field` for your own types.
- Your own types: `define City(name is str, temp is int)` (now `group`), then `City("Delhi", 31)`, `city.temp`, `city.temp += 1`. A type can hold a list of itself, for trees.
- Loops: `for x in list`, `for letter in text`, `for i in range(10)`.
- `xs is list[int] = []` says what an empty list holds. `r is int` on its own line also works, with the value given later (added because Sahil wrote it that way).

**Memory**

- Every value has one owner and is freed after its last use. Nothing to write in your code, no garbage collector, no counting.
- `ritsu build --copies file.rit` lists the lines that copy a value.

**Fixed**

- `False` could print as `True` in some programs. This was there since milestone 1.

**Checked**

- More than 3,000 random programs gave the same output in Ritsu and Python, and freed every piece of memory they made. The test is in `tests/fuzz/fuzz.py`. Breaking the compiler on purpose makes it fail, as it should.

**Speed on this Mac**

| Program | Ritsu | Rust | Python |
|---|---|---|---|
| Lists, text and records (`bench/records`) | 1.60s | 1.04s | 8.91s |
| Primes and Fibonacci (`bench/primes`) | 2.80s | 1.43s | not run again |

Building the first one takes 0.12s.

**Not there yet**

- Taking part of a list (`xs[1:3]`), dictionaries, joining lists with `+`, removing an item from the middle.
- Short text is not yet stored without allocating, as Blood does.

## 2026-12-29: Studied Blood, changed the memory design

- Read Blood's docs and the video about it. Findings are in [blood-notes.md](blood-notes.md).
- Memory design changed from reference counting to one owner per value, freed after its last use. The compiler decides when to hand over and when to copy; you write nothing.

## 2026-12-29: Fixed text

- `print("hello")` works. Text can be stored in variables, passed to functions and compared with `==` and `!=`.

## 2026-12-29: Milestone 1, the first working compiler

- `ritsu build` and `ritsu run` turn a `.rit` file into a real Mac program.
- Works: `int`, `float`, `bool`, `func`, `if`/`elif`/`else`, `while`, `break`, `continue`, `return`, `print`, and `->` to convert numbers.
- Mistakes are reported with the line and a mark under the spot. Dividing by zero, a too-big number and endless recursion stop the program with a message.
- Fixed while testing: `ritsu build` could overwrite its own source file, and an empty `return` in a function that gives back a value broke the compiler.
- Speed on one small program: builds in 0.10s, runs about 10x faster than Python and takes 2x as long as Rust.

## 2026-12-29: The syntax was settled

- Named Ritsu (律), files end in `.rit`.
- `func` instead of `def`, `define` for your own types, `is` to say what type something is, `->` for "turns into".
