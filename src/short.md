# Ritsu, short syntax (`.ria`)

For AI agents: the same language as the long syntax (`.ri`), in fewer tokens. `ritsu translate app.ria` prints the long form for a person, and `app.ri` the short one. Run with `ritsu run app.ria --agent`. Methods and built-ins (`file.`, `http.`, `math.`, `len`, `range`...) are those of the long syntax; how lines are written is only as shown here.

```ria
group City name temp:int=20
LIMIT=30

hottest cities:[City]
 return max cities by=.temp

half n:int -> int
 if n%2==1: fail f"{n} is odd"
 n//2

greet name loud=False "Say hello."
 "HI "+name if loud else "hi "+name

cities=[City('Delhi 31) City('Leh)]
print hottest(cities).name half(8) greet('bo loud=True) # prints Delhi 4 HI bo

op='add
if op==
 'add: print 2+3 # prints 5
 'mul: print 2*3
 else: print "?"

seen:{str int}={}
for i<6
 if i%2==1: continue
 seen[i->str]=i
total=0
for k v in seen: total+=v
n=0
while n<3: n++
print total n # prints 6 3
print [c.temp for c in cities if c.temp>25] {'a:1 'b:2},[1 2 3][1:] # prints [31] {"a": 1, "b": 2} [2, 3]

try: print half(7)
except why: print "no:" why # prints no: 7 is odd

test "half"
 assert half(4)==2
```

- Indent by one space. No `:` where the lines follow below; a block of one line is `if x: print x`.
- A call that is the whole line, or all that follows `=` or `return`, needs no brackets: `print a b`, `x=add n 1`. Elsewhere use them: `len(xs)`.
- With no brackets, an input has no space of its own outside brackets and quotes: `f a+1`, never `f a + 1`. Write a comma before one that starts with `-`, `(` or `[`: `f a,-1`. `a-b` and `a - b` both take away.
- `'word` is `"word"`. Other texts need quotes. `f"..."` and `h"..."` as usual.
- A function is its name and inputs: `area w:int h:int=1 -> int`. An input with no type is a str, or has the type of its value. No commas, no `:`, no `func`. A text on that line says what it does.
- A value alone on the LAST line of a function is given back. A call there is not: write `return f x`. Inside `if` or a loop, write `return`.
- Types: `int float bool str`, `[int]`, `{str int}`, a group. `x->str` changes type.
- `x:[int]=[]` for an empty list. `n++` adds 1. `for i<n` counts from 0.
- `parallel` runs the lines below at once; also `parallel for`.

## Tools, agents, web

```ria
tool weather city -> str "Current weather for a city."
 return http.get "https://wttr.in/"+city+"?format=3"

agent helper claude-opus-5-6 weather "Answer in one short sentence."

ask city
 return helper.ask(f"Umbrella in {city}?")

page /hello/{name}/{times:int}
 f"hello {name} "*times

post /notes text
 file.append "notes.txt" text+"\n"
 http.redirect "/"

serve on 8080
```

- `agent name model tools... "told before every question"`. `helper.ask(q)->[str]` asks for that type. `talk=helper()` then `talk.ask q` remembers.
- A page's inputs come from its address, a form, JSON or `?name=`. `sqlite.run` is a call like `file.append`. `serve on 8080` starts pages; `serve weather` offers tools over MCP. Either goes last.
- `import helpers` reads `helpers.ria` or `helpers.ri`.
