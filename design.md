# Design: Ritsu, our own language for writing AI agents

The language is **Ritsu** (律: rule, rhythm). The command is `ritsu` and files end in `.rit`.

## Why

A language that reads like Python, compiles to fast native programs, builds quickly, and makes writing AI agents short.

## Goals

- Indentation-based syntax that a Python user can read without a guide.
- Native executables from our own compiler. No translating into another language.
- Small programs build in under 1 second.
- Compute-heavy loops within about 2x of Rust. This is a target to measure, not a promise.
- Tools and agents are part of the language. The first thing it should be best at: a tool server for AI apps in a few lines, shipped as one program.
- Errors point at the exact spot and suggest a fix.

## Not in the first version

Classes and inheritance, generics of your own, a package manager, an editor plugin, a compiler written in itself.

## Approaches considered

| Approach | Trade-off | Decision |
|---|---|---|
| Translate to Go | Quickest to useful, but the compiler and runtime are Go's | Rejected: you want your own |
| Translate to Rust | Fast programs, slow builds, Rust's errors show through | Rejected |
| Our own compiler with Cranelift for machine code | We write parser, types, memory and runtime; Cranelift turns our output into CPU instructions | **Chosen** |
| Also write the machine code generator | Fully ours, much more work, likely slower programs | Not for now; can replace Cranelift later |

## How it works

`ritsu build app.rit` runs: read text → parse → check types → our intermediate form → our optimizer → Cranelift → object file → link with our runtime → executable. `ritsu run app.rit` builds and runs.

Our optimizer leaves out checks that it has proved can not fail, and tightens loops. If it is not certain, the check stays.

The compiler and runtime are written in Rust. Your Mac already has Rust and Apple's linker.

Programs can be built for other computers: `ritsu build app.rit --for linux`. Each program is one file that needs nothing installed.

## The language

```
group City(name is str, temp is int)

func hottest(cities is list[City]):
    return max(cities, by=.temp)

tool weather(city is str) -> str:
    "Current weather for a city."
    return http.get("https://wttr.in/" + city + "?format=3")

agent helper:
    model: "claude-opus-5-6"
    tools: [weather]

print(helper.ask("Do I need an umbrella in Delhi?"))

serve [weather]   # the same tool, offered to other AI apps over MCP
```

Decisions I made (change any of them):

- **Types:** written on function inputs; the return type and everything inside are worked out automatically. A function that calls itself must state its return type. Knowing types before running is what makes it fast.
- **Short forms:** `group` makes your own bundle of named values on one line. A quick one needs no setup: `(name = "Delhi", temp = 31)`. It can be used where a named group with the same values is wanted. A name and its type are joined with `is`, so `is` is not used to compare two values; that is `==`. Functions start with `func`; writing `def` or `name: str` gets an error that shows the right form. `max`, `min` and `sort` take a field, written `by=.temp`, so no loop or lambda is needed.
- **Changing type:** `->` means "turns into". In a signature it is what the function gives back; inside a function it converts a value, as in `amount = price -> int`. With groups and lists it means JSON: `city -> str` writes it and `page -> City` reads it. A value that can't be converted stops the program with the line number.
- **Numbers:** `int` is 64-bit and `float` is a decimal number. An int that grows too big stops the program instead of wrapping round. `/` gives a float; `//` and `%` round down, as in Python. `->` applies to everything on its left, so use brackets to convert only part.
- **Memory:** every value has one owner and is freed right after its last use, as in Blood. There is no garbage collector and no counting. Unlike Blood, you never write `mut`, `move` or `.clone()`; the compiler decides:
  - Passing a value to a function lends it, without copying.
  - `b = a` hands the value over if `a` is not used again. If both are still used, `b` gets its own copy.
  - So changing `b` never changes `a`. This is different from Python, where both names share one list.
  - A function can't change the caller's list behind its back. It returns the new one: `cities = add(cities)`, which does not copy.
  - Data can't point back at itself, so nothing leaks.
  - The cost is that some copies are not visible in the code. `ritsu build --copies` lists every line that makes one.
- **Errors at runtime:** the program stops with a message and line number, unless it happens under `try:`. `except why:` gets the message. There are no kinds of errors to choose between, and no None: `get(key, default)` and `find` (-1) say what to do when something isn't there.
- **Fixed values:** functions see only their inputs and what they make, plus names that are set once at the top to a fixed value. So a function never depends on when it is called.
- **Several files:** `import helpers` reads `helpers.rit` from the folder of the main file. Imported files can't have loose lines, so importing never does anything by itself.
- **Tools:** the compiler builds the description the model needs from the function's name, types and docstring. A tool without that text is not accepted. If a tool fails while a model is using it, the model is told why and the program goes on.
- **Serving:** over MCP, through the program's normal input and output. What the program prints goes to the error output instead.
- **Agents:** Claude first. The API key is read from an environment variable and never stored in the program. Text on an agent's first lines is what the model is told before every question. `helper.ask("...") -> City` makes the model answer in that form. Each `helper.ask` starts afresh; `talk = helper()` is a conversation that remembers. A conversation is a plain value like any other, so copying, saving and loading need nothing new, and no conversation can see another.
- **Web pages:** `page "/users/{id is int}":` is a function that a visitor calls. Its inputs are typed, so they are checked before the page runs. What it gives back decides what is sent: text, a web page (`h"..."`) or JSON.
  - `serve on 8080` is open to this computer only, because that is right while you are writing. Opening it to others takes a longer line on purpose: `serve on "0.0.0.0:8080"`. There is no https; a proxy in front does that.
  - `h"<p>{name}</p>"` makes every value safe, by where it stands. Where no text can be made safe (in scripts, styles, tag names, settings without quotes) the program does not build. `html(text)` is the one way round it, and easy to look for.
  - There is no memory that pages share: what lasts goes in a file. Pages that change files take turns and pages that read them wait, so two visitors can't undo each other's work. A page lets others go first while it waits for the network or an AI model. The compiler works out which pages touch files.
  - A failing page is told to you, not to its visitor.
  - Requests that are not exactly right are refused, and so are changes that another site asks for.
- **Running things at once:** a `parallel:` block, each line on its own thread, and `parallel for`, whose rounds can only add to what is outside. That is checked before the program runs, so there are no races and the result is always the same.
- **Guide inside the compiler:** `ritsu guide` prints a one-page reference for people and AI models, plus a skill file for coding agents. It works offline.
- **Tests in the language:** `test "name":` blocks, run by `ritsu test`.
- **Two syntaxes, one language:** `.rit` is for people and reads in full. `.rita` is for AI agents and costs fewer tokens: it leaves out `func`, `return` on a last line, most brackets, commas and quotes. Both are read into the same tree, and the compiler works from the long form made out of it, so the two cannot mean different things. `ritsu translate` goes either way and checks that what it wrote reads back as the same program. What could be read two ways is refused.
- **Two error styles:** errors read in full for people, and `--agent` prints a short form that costs a model fewer tokens. Both come from the same error, so they cannot disagree.

```
line 4: "totl" doesn't exist. Did you mean "total"?
  total = totl + 1
          ^^^^

4:11 unknown totl -> total        (ritsu build --agent)
```

## Build order

Each step ends with something you can run.

1. Numbers, functions, `if`, `while`, `print`, compiled to a native program. **Done.**
2. Text, lists, your own types, `for`, and memory freeing. **Done.**
3. Clear error messages, including a warning when a function changes its input but never returns it. **Done.**
4. HTTP and JSON. **Done.**
5. `tool`, `serve` and `agent`, with `ritsu guide`. **Done.**
6. `parallel`, dictionaries, `try`, files, tests, `import`, and speed measurements against Rust and Python. **Done.**
7. Web pages, and conversations with agents. **Done.**
8. A short syntax for agents, and translation between the two. **Done.**

Possible next steps: an editor plugin, databases, keeping small values inside others instead of apart (faster), opening pages in tests, tool servers that are reached over the web.

## Learned from Rattle and Blood

- **Taken:** the offline guide and agent skill file, tests written in the language (both from Blood's approach, the skill file from Rattle's too).
- **Taken from Blood's memory design:** one owner per value, freed after its last use, with no counting. See [the notes](blood-notes.md).
- **Left:** Rattle's machine-checked proofs, and the ownership words and effect declarations you have to write in Blood. They add power but make the language harder to learn, which works against "easy like Python".

## How we know it works

Every step has example programs with expected output, run as tests. Agent features are tested against a fake model server, so tests need no key and cost nothing. A real model call is a manual check with your key.
