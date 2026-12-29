"""Random programs with dicts, parts, f"..." and the short forms, compared with
the same program in Python.

    python3 tests/fuzz/forms.py path/to/ritsu folder seconds [seed]
"""
import os
import random
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

# Shows a value the way Ritsu does.
PRELUDE = '''
import math
def show(v):
    if isinstance(v, bool) or isinstance(v, (int, float)): return repr(v)
    if isinstance(v, str): return '"' + v.replace("\\\\", "\\\\\\\\").replace('"', '\\\\"') + '"'
    if isinstance(v, list): return "[" + ", ".join(map(show, v)) + "]"
    return "{" + ", ".join(show(k) + ": " + show(x) for k, x in v.items()) + "}"
def out(*vs): print(*[v if isinstance(v, str) else show(v) for v in vs])
def insert(xs, i, x): xs.insert(i, x)
def add(xs, x): xs.append(x)
def pop(d, k): return d.pop(k)
'''

WORDS = ["a", "b", "ab", "", "hello", "héé", "日本", "a much longer word than most", "x y", "Z"]


class Maker:
    def __init__(self, rng):
        self.r = rng
        self.ritsu, self.python = [], []
        self.loops = 0

    def line(self, ritsu, python=None, depth=0):
        self.ritsu.append("    " * depth + ritsu)
        self.python.append("    " * depth + (ritsu if python is None else python))

    def int(self, deep=1):
        r = self.r
        kinds = ["n", "small", "len", "find", "get", "choose", "sum", "power"] if deep > 0 else ["n", "small"]
        kind = r.choice(kinds)
        if kind == "n":
            return r.choice(["n", "m"])
        if kind == "small":
            return str(r.randint(-6, 12)) if r.random() < 0.9 else str(r.randint(-10**9, 10**9))
        if kind == "len":
            return f"len({self.r.choice([self.ints, self.words, self.text, self.ages, self.names])(deep - 1)})"
        if kind == "find":
            return f"{r.choice(['s', 't'])}.{r.choice(['find', 'count'])}({self.text(0)})"
        if kind == "get":
            return f"ages.get({self.text(deep - 1)}, {self.int(deep - 1)})"
        if kind == "choose":
            return f"({self.int(deep - 1)} if {self.bool(deep - 1)} else {self.int(deep - 1)})"
        if kind == "sum":
            return f"sum({self.ints(deep - 1)})"
        return f"({r.randint(-5, 5)}) ** {r.randint(0, 9)}"

    def bool(self, deep=1):
        r = self.r
        kind = r.randrange(6)
        if kind == 0:
            return f"{self.int(deep - 1)} {r.choice(['<', '>', '==', '!=', '<=', '>='])} {self.int(deep - 1)}"
        if kind == 1:
            return f"{self.text(deep - 1)} {r.choice(['in', 'not in'])} {r.choice(['ages', 'ws', 's'])}"
        if kind == 2:
            return f"{self.int(deep - 1)} {r.choice(['in', 'not in'])} {r.choice(['names', 'xs'])}"
        if kind == 3:
            return f"{self.ints(deep - 1)} == {self.ints(deep - 1)}"
        if kind == 4:
            return f"{self.ages(deep - 1)} {r.choice(['==', '!='])} {self.ages(deep - 1)}"
        return f"(not ({self.int(0)} < {self.int(0)}))"

    def part(self):
        ends = [r if (r := self.r.choice(["", "n", None])) is not None else str(self.r.randint(-6, 7)) for _ in range(2)]
        return f"[{ends[0]}:{ends[1]}]"

    def text(self, deep=1):
        r = self.r
        kind = r.choice(["name", "word"] if deep <= 0 else ["name", "word", "part", "join", "mixed", "get", "choose", "times"])
        if kind == "name":
            return r.choice(["s", "t"])
        if kind == "word":
            return '"' + r.choice(WORDS) + '"'
        if kind == "part":
            return r.choice(["s", "t"]) + self.part()
        if kind == "join":
            return f"({self.text(deep - 1)} + {self.text(deep - 1)})"
        if kind == "mixed":
            return self.mixed(deep - 1)
        if kind == "get":
            return f"names.get({self.int(deep - 1)}, {self.text(deep - 1)})"
        if kind == "times":
            return f"({self.text(deep - 1)} * {r.randint(-1, 3)})"
        return f"({self.text(deep - 1)} if {self.bool(deep - 1)} else {self.text(deep - 1)})"

    def mixed(self, deep):
        r = self.r
        out = ""
        for _ in range(r.randint(0, 4)):
            kind = r.randrange(4)
            if kind == 0:
                out += r.choice(["-", " and ", "{{", "}}", "日", "a longer piece of text here "])
            elif kind == 1:
                look = r.choice(["", "", ":5", ":<5", ":>7", ":^6", ":03", ":012", ":,", ":>12,", ":.2f", ":,.1f", ":.1%", ":08.3f"])
                out += "{" + self.int(deep) + look + "}"
            elif kind == 2:
                out += "{" + self.text(min(deep, 0)).replace('"', "'") + r.choice(["", "", ":6", ":>6", ":^7", ":<3"]) + "}"
            else:
                look = r.choice([":.0f", ":.1f", ":.3f", ":>9.2f", ":,.2f", ":09.1f", ":.2%", ":<8.1f", ":^10.3f"])
                out += "{" + r.choice(["f", "g", f"f * {r.randint(-3, 900)}.5", "g ** 2"]) + look + "}"
        return f'f"{out}"'

    def ints(self, deep=1):
        r = self.r
        kind = r.choice(["name", "some"] if deep <= 0 else ["name", "some", "part", "join", "each", "values", "sort", "times", "only"])
        if kind == "name":
            return r.choice(["xs", "ys"])
        if kind == "some":
            return "[" + ", ".join(self.int(deep - 1) for _ in range(r.randint(1, 4))) + "]"
        if kind == "part":
            return r.choice(["xs", "ys"]) + self.part()
        if kind == "join":
            return f"({self.ints(deep - 1)} + {self.ints(deep - 1)})"
        if kind == "each":
            self.loops += 1
            i = f"i{self.loops}"
            return f"[{r.choice([i, i + ' + n', 'm', i + ' - ' + self.int(0)])} for {i} in {r.choice([self.ints(deep - 1), f'range({r.randint(0, 6)})'])}]"
        if kind == "only":
            self.loops += 1
            i = f"i{self.loops}"
            return f"[{i} for {i} in {self.ints(deep - 1)} if {i} {r.choice(['<', '>'])} {self.int(0)}]"
        if kind == "values":
            return "VALUES(ages)" if r.random() < 0.5 else "KEYS(names)"
        if kind == "sort":
            return f"sorted({self.ints(deep - 1)})"
        return f"({self.ints(deep - 1)} * {r.randint(0, 2)})"

    def words(self, deep=1):
        r = self.r
        kind = r.choice(["name", "some"] if deep <= 0 else ["name", "some", "part", "keys", "each"])
        if kind == "name":
            return "ws"
        if kind == "some":
            return "[" + ", ".join(self.text(deep - 1) for _ in range(r.randint(1, 3))) + "]"
        if kind == "part":
            return "ws" + self.part()
        if kind == "keys":
            return r.choice(["KEYS(ages)", "VALUES(names)"])
        self.loops += 1
        w = f"w{self.loops}"
        return f"[{r.choice([w, w + ' + s', w + '.upper()'])} for {w} in {self.words(deep - 1)}]"

    def ages(self, deep=1):
        r = self.r
        kind = r.choice(["name", "some"] if deep <= 0 else ["name", "some", "each"])
        if kind == "name":
            return "ages"
        if kind == "some":
            return "{" + ", ".join(f"{self.text(deep - 1)}: {self.int(deep - 1)}" for _ in range(r.randint(1, 4))) + "}"
        self.loops += 1
        w = f"w{self.loops}"
        return "{" + f"{w}: {r.choice(['len(' + w + ')', 'n', self.int(0)])} for {w} in {self.words(deep - 1)}" + "}"

    def names(self, deep=1):
        if deep <= 0 or self.r.random() < 0.5:
            return "names"
        return "{" + ", ".join(f"{self.int(deep - 1)}: {self.text(deep - 1)}" for _ in range(self.r.randint(1, 4))) + "}"

    def step(self, depth):
        r = self.r
        kind = r.randrange(19)
        pad = lambda line: self.line(line, None, depth)
        if kind == 0:
            pad(f"ages[{self.text()}] = {self.int()}")
        elif kind == 1:
            pad(f"names[{self.int()}] = {self.text()}")
        elif kind == 2:
            key = self.text()
            pad(f"if {key} in ages:")
            self.line(f"print(ages.pop({key}))", f"out(ages.pop({key}))", depth + 1)
        elif kind == 3:
            key = self.int(0)
            pad(f"if {key} in names:")
            self.line(f"print(names.pop({key}), names)", f"out(names.pop({key}), names)", depth + 1)
        elif kind == 4:
            pad(f"n = {self.int()} % 1000")
        elif kind == 5:
            pad(f"m = {self.int()} % 7")
        elif kind == 6:
            pad(f"s = {self.text(2)}[:30]")
        elif kind == 7:
            pad(f"t = {self.text()}[:30]")
        elif kind == 8:
            pad(f"xs = {self.ints(2)}[:12]")
        elif kind == 9:
            pad(f"ys = ({self.ints()} + ys)[:9]")
        elif kind == 10:
            pad(f"xs.insert({self.int(0)}, {self.int()})")
        elif kind == 11:
            pad(f"if {self.r.choice(['n', 'm'])} < len(xs):")
            self.line("print(xs.pop(-1), xs)", "out(xs.pop(-1), xs)", depth + 1)
        elif kind == 12:
            pad(f"ws = {self.words(2)}[:8]")
        elif kind == 13:
            pad(f"ages = {self.ages(2)}")
        elif kind == 14 and depth < 2:
            self.loops += 1
            k, v = f"k{self.loops}", f"v{self.loops}"
            over = self.r.choice(["ages", "names", "ws", "xs", "s"])
            if over in ("ages", "names"):
                self.line(f"for {k}, {v} in {over}:", f"for {k}, {v} in list({over}.items()):", depth)
            else:
                self.line(f"for {k}, {v} in {over}:", f"for {k}, {v} in enumerate(list({over})):", depth)
            self.line(f"print({k}, {v})", f"out({k}, {v})", depth + 1)
            for _ in range(self.r.randint(0, 2)):
                self.step(depth + 1)
        elif kind == 15 and depth < 2:
            pad(f"if {self.bool()}:")
            self.step(depth + 1)
        elif kind == 16:
            pad(f"names = {self.names(2)}")
        elif kind == 17:
            pad(f"f = {self.r.choice(['0.5', '-2.25', '1234567.891', '0.045', '1e-7', '99.995', '-0.5'])}")
            pad(f"g = f * {self.int(0)}")
        else:
            self.show(depth)

    def show(self, depth):
        makers = [self.int, self.text, self.ints, self.words, self.ages, self.names, self.bool]
        values = ", ".join(self.r.choice(makers)(2) for _ in range(self.r.randint(1, 3)))
        self.line(f"print({values})", f"out({values})", depth)

    def program(self):
        starts = ['ages = {"a": 1, "hello": 2}', 'names = {1: "a", 7: "b"}', "xs = [3, 1, 2]", "ys = [5]", 'ws = ["b", "a"]',
                  's = "héllo"', 't = ""', "n = 3", "m = 2", "f = 1.5", "g = -0.25"]
        for start in starts:
            self.line(start)
        for _ in range(self.r.randint(10, 45)):
            self.step(0)
        for name in ["ages", "names", "xs", "ys", "ws", "s", "t", "n", "m"]:
            self.line(f"print({name})", f"out({name})")
        ritsu, python = "\n".join(self.ritsu) + "\n", PRELUDE + "\n".join(self.python) + "\n"
        for name in ["VALUES", "KEYS"]:
            ritsu = re.sub(name + r"\((\w+)\)", lambda m: f"{m[1]}.{name.lower()}()", ritsu)
            python = re.sub(name + r"\((\w+)\)", lambda m: f"list({m[1]}.{name.lower()}())", python)
        return ritsu.replace("sorted(", "sort("), python


def compare(ritsu, folder, seed):
    """Whether it stopped early, and what is wrong."""
    source, python = Maker(random.Random(seed)).program()
    paths = [os.path.join(folder, f"form{seed}.{kind}") for kind in ("rit", "py")]
    for path, text in zip(paths, (source, python)):
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)
    env = {**os.environ, "RITSU_MEMORY": "1", "MallocScribble": "1", "PYTHONIOENCODING": "utf-8"}
    want = subprocess.run([sys.executable, paths[1]], capture_output=True, env=env)
    got = subprocess.run([ritsu, "run", paths[0]], capture_output=True, env=env)
    out, err = got.stdout.replace(b"\r\n", b"\n"), got.stderr.decode()
    memory = err.strip().split("\n")[-1].split()
    stopped = want.returncode != 0 or "too big for an int" in err
    if want.returncode != 0 and got.returncode != 1:
        return True, f"seed {seed}: Python stopped and Ritsu did not\n{want.stderr.decode()}"
    if not stopped and (got.returncode or out != want.stdout.replace(b"\r\n", b"\n") or memory[1:2] != memory[3:4]):
        lines = zip(out.decode().split("\n"), want.stdout.decode().replace("\r\n", "\n").split("\n"))
        first = next((f"got  {a}\nwant {b}" for a, b in lines if a != b), "")
        return False, f"seed {seed}: {paths[0]} differs, status {got.returncode}\n{first}\n{err}"
    for path in paths:
        os.remove(path)
    return stopped, ""


def main():
    ritsu, folder, seconds = sys.argv[1], sys.argv[2], float(sys.argv[3])
    seed = int(sys.argv[4]) if len(sys.argv) > 4 else random.randrange(10**9)
    os.makedirs(folder, exist_ok=True)
    end, count, stopped = time.time() + seconds, 0, 0
    with ThreadPoolExecutor(4) as pool:
        while time.time() < end:
            for early, wrong in pool.map(lambda s: compare(ritsu, folder, s), range(seed, seed + 16)):
                if wrong:
                    sys.exit(wrong)
                count, stopped = count + 1, stopped + early
            seed += 16
    print(f"{count} programs agreed ({stopped} stopped early)")


main()
