"""Make random programs, run them in Ritsu and in Python, and compare.

Each statement is written twice. The Python version copies everything it keeps
(copy.deepcopy), which is what Ritsu promises, so the outputs must be equal.
Ritsu must also free every piece of memory it made.

usage: fuzz.py <ritsu> <folder> <seconds> <first seed>
"""
import os, random, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

HEAD_PY = '''import copy
class P:
    def __init__(s, n, t, k): s.n, s.t, s.k = n, t, k
    def __eq__(a, b): return (a.n, a.t, a.k) == (b.n, b.t, b.k)
def c(x): return copy.deepcopy(x)
def show(x):
    if isinstance(x, P): return "P(n=" + show(x.n) + ", t=" + show(x.t) + ", k=" + show(x.k) + ")"
    if isinstance(x, list): return "[" + ", ".join(map(show, x)) + "]"
    if isinstance(x, str): return '"' + x + '"'
    return str(x)
def out(*xs): print(*[x if isinstance(x, str) else show(x) for x in xs])
def best(xs, key, big):
    r = xs[0]
    for x in xs[1:]:
        if (key(x) > key(r)) if big else (key(x) < key(r)): r = x
    return r
'''
HEAD_RIT = 'group P(n is int, t is str, k is list[str])\n'
TYPES = ['int', 'str', 'list[str]', 'P', 'list[P]', 'list[list[str]]']


class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed); self.seed = seed
        self.rit, self.py, self.count, self.funcs = [], [], 0, []
        # Inside a "try", or a function only used in one: things may go wrong.
        self.tried = 0

    def name(self):
        self.count += 1
        return f'v{self.count}'

    def pick(self, scope, ty):
        found = [n for n, t in scope.items() if t == ty]
        return self.r.choice(found) if found else None

    def expr(self, scope, ty, d=0):
        """(ritsu, python). The python value may be shared; keepers copy it."""
        r = self.r
        if r.random() < 0.55:
            v = self.pick(scope, ty)
            if v: return v, v
        if self.tried and ty in ('str', 'P', 'list[str]') and r.random() < 0.12:
            v = self.pick(scope, f'list[{ty}]'); n = r.randrange(-2, 4)
            if v: return f'{v}[{n}]', f'{v}[{n}]'
        fs = [f for f in self.funcs if f[2] == ty and (self.tried or not f[3])]
        if fs and d < 3 and r.random() < 0.3:
            f = r.choice(fs)
            args = [self.given(scope, t, d + 1) for t in f[1]]
            return (f'{f[0]}({", ".join(a for a, _ in args)})', f'{f[0]}({", ".join(f"c({b})" for _, b in args)})')
        if ty not in ('int', 'str') and d < 3 and r.random() < 0.08:
            # To JSON and back.
            a = self.expr(scope, ty, d + 1); return f'(({a[0]} -> str) -> {ty})', f'c({a[1]})'
        if ty == 'int':
            k = r.randrange(4) if d < 3 else 0
            if k == 1:
                a = self.expr(scope, r.choice(['list[str]', 'str', 'list[P]']), d + 1); return f'len({a[0]})', f'len({a[1]})'
            if k == 2:
                a = self.expr(scope, 'P', d + 1); return f'{self.wrap(a[0])}.n', f'{a[1]}.n'
            if k == 3:
                a, b = self.expr(scope, 'int', d + 1), self.expr(scope, 'int', d + 1); return f'({a[0]} + {b[0]})', f'({a[1]} + {b[1]})'
            n = str(r.randrange(9)); return n, n
        if ty == 'str':
            k = r.randrange(6) if d < 3 else 0
            if k in (1, 2):
                a, b = self.expr(scope, 'str', d + 1), self.expr(scope, 'str', d + 1); return f'({a[0]} + {b[0]})', f'({a[1]} + {b[1]})'
            if k == 3:
                a = self.expr(scope, 'P', d + 1); return f'{a[0]}.t', f'{a[1]}.t'
            if k == 4:
                a = self.expr(scope, 'int', d + 1); return f'({a[0]} -> str)', f'str({a[1]})'
            if k == 5:
                a = self.expr(scope, 'list[str]', d + 1); return f'{a[0]}.join("-")', f'"-".join({a[1]})'
            s = r.choice(['"a"', '"bc"', '""', '"xyz"']); return s, s
        if ty == 'P':
            if d < 3 and r.random() < 0.35:
                a = self.expr(scope, 'list[P]', d + 1); f = r.choice(['max', 'min']); by = r.choice(['n', 't'])
                e = self.expr({}, 'P', 3)
                return (f'{f}(plus({a[0]}, {e[0]}), by=.{by})', f'best(plus(c({a[1]}), c({e[1]})), lambda x: x.{by}, {f == "max"})')
            a, b, k = self.expr(scope, 'int', d + 1), self.expr(scope, 'str', d + 1), self.expr(scope, 'list[str]', d + 1)
            return f'P({a[0]}, {b[0]}, {k[0]})', f'P({a[1]}, {b[1]}, c({k[1]}))'
        inner = ty[5:-1]
        k = r.random()
        if d < 3 and k < 0.15 and inner in ('str', 'P'):
            a = self.expr(scope, ty, d + 1); by = r.choice(['n', 't'])
            if inner == 'P': return f'sort({a[0]}, by=.{by})', f'sorted(c({a[1]}), key=lambda x: x.{by})'
            return f'sort({a[0]})', f'sorted(c({a[1]}))'
        if d < 3 and k < 0.25:
            a = self.expr(scope, ty, d + 1); return f'reverse({a[0]})', f'c({a[1]})[::-1]'
        if d < 3 and k < 0.35 and inner == 'str':
            a = self.expr(scope, 'P', d + 1); return f'{a[0]}.k', f'{a[1]}.k'
        items = [self.expr(scope, inner, d + 1) for _ in range(r.randrange(1, 3) if d < 3 else 1)]
        return '[' + ', '.join(a for a, _ in items) + ']', '[' + ', '.join(f'c({b})' for _, b in items) + ']'

    def wrap(self, s): return s

    def given(self, scope, ty, d):
        """A value for a place whose type is known, where a group needs no name."""
        if ty != 'P' or self.r.random() < 0.5: return self.expr(scope, ty, d)
        a, b, k = self.expr(scope, 'int', d + 1), self.expr(scope, 'str', d + 1), self.expr(scope, 'list[str]', d + 1)
        parts = [f'n = {a[0]}', f't = {b[0]}', f'k = {k[0]}']; self.r.shuffle(parts)
        return f'({", ".join(parts)})', f'P({a[1]}, {b[1]}, c({k[1]}))'

    def cond(self, scope):
        ty = self.r.choice(TYPES); a, b = self.expr(scope, ty, 2), self.expr(scope, ty, 2)
        if self.r.random() < 0.3:
            x, xs = self.expr(scope, 'str', 2), self.expr(scope, 'list[str]', 2)
            return f'{x[0]} in {xs[0]} or {a[0]} == {b[0]}', f'{x[1]} in {xs[1]} or {a[1]} == {b[1]}'
        return f'{a[0]} == {b[0]}', f'{a[1]} == {b[1]}'

    def put(self, ind, a, b):
        self.rit.append('    ' * ind + a + '\n'); self.py.append('    ' * ind + b + '\n')

    def block(self, scope, ind, n, loop, ret, fixed):
        """fixed: loop variables, which can't be changed in place."""
        for _ in range(n):
            self.stmt(scope, ind, loop, ret, fixed)

    def stmt(self, scope, ind, loop, ret, fixed):
        r, k = self.r, self.r.randrange(21)
        free = {n: t for n, t in scope.items() if n not in fixed}
        if k < 3:
            ty = r.choice(TYPES); a = self.expr(scope, ty); v = self.name()
            self.put(ind, f'{v} = {a[0]}', f'{v} = c({a[1]})'); scope[v] = ty
        elif k < 6 and scope:
            v = r.choice(list(scope)); a = self.expr(scope, scope[v])
            self.put(ind, f'{v} = {a[0]}', f'{v} = c({a[1]})')
        elif k < 8:
            ty = r.choice(TYPES[2:3] + TYPES[4:]); v = self.pick(free, ty)
            if v:
                a = self.given(scope, ty[5:-1], 0); self.put(ind, f'{v}.add({a[0]})', f'{v}.append(c({a[1]}))')
        elif k == 8:
            v = self.pick(free, 'P')
            if v:
                f, ty = r.choice([('n', 'int'), ('t', 'str'), ('k', 'list[str]')]); a = self.expr(scope, ty)
                self.put(ind, f'{v}.{f} = {a[0]}', f'{v}.{f} = c({a[1]})')
        elif k in (9, 10):
            ty = r.choice(['list[str]', 'list[P]', 'list[list[str]]']); v = self.pick(free, ty)
            if v:
                self.put(ind, f'if len({v}) > 0:', f'if len({v}) > 0:')
                m = r.randrange(4); w = self.name(); other = self.expr(scope, ty[5:-1], 2)
                if m == 0: self.put(ind + 1, f'{v}[-1] = {v}[0]', f'{v}[-1] = c({v}[0])')
                elif m == 1: self.put(ind + 1, f'print({v}[0], {v}.pop(), {v})', f'out(c({v}[0]), {v}.pop(), {v})')
                elif m == 2:
                    self.put(ind + 1, f'{w} = [{v}[0], {v}.pop(), {other[0]}]', f'{w} = [c({v}[0]), {v}.pop(), c({other[1]})]')
                    self.put(ind + 1, f'print({w})', f'out({w})')
                else: self.put(ind + 1, f'{v}[0] = {other[0]}', f'{v}[0] = c({other[1]})')
        elif k == 11:
            a = [self.expr(scope, r.choice(TYPES)) for _ in range(2)]
            self.put(ind, f'print({a[0][0]}, {a[1][0]})', f'out({a[0][1]}, {a[1][1]})')
        elif k == 12 and ind < 4:
            c = self.cond(scope); self.put(ind, f'if {c[0]}:', f'if {c[1]}:')
            self.block(dict(scope), ind + 1, r.randrange(1, 4), loop, ret, fixed); self.put(ind + 1, 'print(1)', 'print(1)')
            if r.random() < 0.5:
                self.put(ind, 'else:', 'else:'); self.put(ind + 1, 'print(2)', 'print(2)')
                self.block(dict(scope), ind + 1, r.randrange(1, 4), loop, ret, fixed)
        elif k in (13, 14) and ind < 3:
            v = self.name(); inner = dict(scope)
            if r.random() < 0.3:
                self.put(ind, f'for {v} in range(3):', f'for {v} in range(3):'); inner[v] = 'int'; f2 = fixed
            else:
                ty = r.choice(['list[str]', 'list[P]', 'list[list[str]]']); a = self.expr(scope, ty, 1)
                named = self.pick(scope, ty)
                if named and r.random() < 0.7: a = (named, named)
                self.put(ind, f'for {v} in {a[0]}:', f'for {v} in c({a[1]}):')
                inner[v] = ty[5:-1]; f2 = fixed | {v}
            self.put(ind + 1, 'tick = 1', 'tick = 1')
            self.block(inner, ind + 1, r.randrange(1, 5), True, ret, f2)
            if r.random() < 0.3 and v in f2:
                # Read the list for the last time while its item is still in use.
                c = self.cond(inner); self.put(ind + 1, f'if {c[0]}:', f'if {c[1]}:')
                self.put(ind + 2, f'print({a[0]})', f'out({a[1]})'); self.put(ind + 2, f'print({v})', f'out({v})')
                self.put(ind + 2, 'break', 'break')
        elif k == 15 and loop:
            c = self.cond(scope); self.put(ind, f'if {c[0]}:', f'if {c[1]}:')
            w = r.choice(['break', 'continue']); self.put(ind + 1, w, w)
        elif k == 16 and ret:
            c = self.cond(scope); a = self.given(scope, ret, 0)
            self.put(ind, f'if {c[0]}:', f'if {c[1]}:'); self.put(ind + 1, f'return {a[0]}', f'return c({a[1]})')
        elif k in (17, 18) and ind < 4:
            self.put(ind, 'try:', 'try:')
            self.tried += 1
            self.block(dict(scope), ind + 1, r.randrange(1, 6), loop, ret, fixed); self.risk(dict(scope), ind + 1, fixed)
            self.tried -= 1
            self.put(ind + 1, 'print("fine")', 'print("fine")')
            self.put(ind, r.choice(['except:', f'except {self.name()}:']), 'except (ValueError, IndexError):')
            self.put(ind + 1, 'print("caught")', 'print("caught")')
            self.block(dict(scope), ind + 1, r.randrange(3), loop, ret, fixed)
        elif k in (19, 20) and self.tried:
            self.risk(scope, ind, fixed)

    def risk(self, scope, ind, fixed):
        """A line that may fail, with something already done by then."""
        r, k = self.r, self.r.randrange(5)
        free = {n: t for n, t in scope.items() if n not in fixed}
        v, n = self.pick(free, r.choice(['list[str]', 'list[P]', 'list[list[str]]'])), r.randrange(-1, 3)
        if k == 0 or not v:
            a = self.expr(scope, 'str'); w = self.name(); scope[w] = 'int'
            self.put(ind, f'{w} = ({a[0]} -> int)', f'{w} = int({a[1]})')
        elif k == 1:
            c = self.cond(scope); a = self.expr(scope, 'str')
            self.put(ind, f'if {c[0]}:', f'if {c[1]}:'); self.put(ind + 1, f'fail({a[0]})', f'raise ValueError({a[1]})')
        elif k == 2:
            self.put(ind, f'print({v}.pop(), {v}[{n}])', f'out({v}.pop(), {v}[{n}])')
        elif k == 3:
            a = self.expr(scope, scope[v][5:-1]); self.put(ind, f'{v}[{n}] = {a[0]}', f'{v}[{n}] = c({a[1]})')
        else:
            a = self.expr(scope, scope[v]); w = self.pick(scope, 'list[str]')
            self.put(ind, f'{v} += {a[0]}', f'{v} = {v} + c({a[1]})')
            if w: self.put(ind, f'print({w}[{n}])', f'out({w}[{n}])')

    def program(self):
        for i in range(self.r.randrange(1, 4)):
            f = f'f{self.seed}_{i}'
            params = [(self.name(), self.r.choice(TYPES)) for _ in range(self.r.randrange(1, 4))]; ret = self.r.choice(TYPES)
            self.put(0, f'func {f}({", ".join(f"{n} is {t}" for n, t in params)}) -> {ret}:', f'def {f}({", ".join(n for n, _ in params)}):')
            self.tried = int(self.r.random() < 0.4); risky = self.tried > 0
            scope = dict(params); self.block(scope, 1, self.r.randrange(1, 7), False, ret, set())
            a = self.given(scope, ret, 0); self.put(1, f'return {a[0]}', f'return c({a[1]})')
            self.funcs.append((f, [t for _, t in params], ret, risky)); self.tried = 0
        self.put(0, f'func main{self.seed}():', f'def main{self.seed}():')
        self.put(1, f'print("seed", {self.seed})', f'print("seed", {self.seed})')
        scope = {}
        self.block(scope, 1, self.r.randrange(8, 22), False, None, set())
        # Not all of them, so that many values are read for the last time earlier on.
        for v in scope:
            if self.r.random() < 0.4: self.put(1, f'print({v})', f'out({v})')
        return ''.join(self.rit), ''.join(self.py)


PLUS_RIT = 'func plus(xs is list[P], x is P):\n    xs.add(x)\n    return xs\n'
PLUS_PY = 'def plus(xs, x):\n    xs.append(c(x))\n    return xs\n'


def whole(seeds):
    """One file holding a program for each seed, because starting a new file is the slow part."""
    made = [Gen(s).program() for s in seeds]
    calls = ''.join(f'main{s}()\n' for s in seeds)
    return HEAD_RIT + PLUS_RIT + ''.join(a for a, _ in made) + calls, HEAD_PY + PLUS_PY + ''.join(b for _, b in made) + calls


def quick(seed):
    """Random loops can grow without end; leave those programs out."""
    try:
        got = subprocess.run([sys.executable, '-I', '-c', whole([seed])[1]], capture_output=True, text=True, timeout=2)
    except subprocess.TimeoutExpired:
        return False
    if got.returncode: print(f'seed {seed}: the Python version failed: {got.stderr[-200:]}')
    return got.returncode == 0 and len(got.stdout) < 100_000


def run(seeds):
    rit, py = whole(seeds)
    base = os.path.join(folder, f's{seeds[0]}_{len(seeds)}')
    exe = base + ('.exe' if os.name == 'nt' else '')
    open(base + '.rit', 'w').write(rit); open(base + '.py', 'w').write(py)
    try:
        want = subprocess.run([sys.executable, '-I', base + '.py'], capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        want = None
    result = 'skipped'
    if want and want.returncode == 0 and len(want.stdout) < 20_000_000:
        built = subprocess.run([ritsu, 'build', base + '.rit', '-o', exe], capture_output=True, text=True)
        if built.returncode: result = 'build: ' + built.stderr[:400]
        else:
            env = {**os.environ, 'RITSU_MEMORY': '1', 'MallocScribble': '1'}
            try: got = subprocess.run([exe], capture_output=True, text=True, timeout=60, env=env)
            except subprocess.TimeoutExpired: got = None
            m = got.stderr.split() if got else []
            # Once more the way people run it, with memory being used again.
            plain = subprocess.run([exe], capture_output=True, text=True, timeout=60, env={**env, 'RITSU_MEMORY': 'pool'}) if got else None
            if got is None: result = 'too slow'
            elif got.returncode: result = f'exit {got.returncode}: {got.stderr[:300]}'
            elif got.stdout != want.stdout: result = 'different output'
            elif plain.returncode or plain.stdout != want.stdout: result = f'different when memory is used again: {plain.returncode} {plain.stderr[:200]}'
            elif len(m) != 5 or m[1] != m[3] or plain.stderr != got.stderr: result = 'leak: ' + got.stderr.strip() + plain.stderr
            else: result = 'ok'
    for end in ['', '.exe', '.rit', '.py']:
        if (result in ('ok', 'skipped') or end in ('', '.exe')) and os.path.exists(base + end): os.remove(base + end)
    return result


def batch(first):
    seeds = [s for s in range(first, first + SIZE) if quick(s)]
    result = run(seeds)
    # Find which program is to blame.
    while result not in ('ok', 'skipped') and len(seeds) > 1:
        half = seeds[:len(seeds) // 2]
        got = run(half)
        if got == 'ok': half = seeds[len(seeds) // 2:]; got = run(half)
        if got == 'ok': break
        seeds, result = half, got
    return seeds, result


SIZE = 60
ritsu, folder, seconds, seed = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
os.makedirs(folder, exist_ok=True)
stop, good, bad = time.time() + seconds, 0, []
with ThreadPoolExecutor(4) as pool:
    while time.time() < stop and not bad:
        for seeds, result in pool.map(batch, range(seed, seed + 4 * SIZE, SIZE)):
            if result == 'ok': good += len(seeds)
            else: bad.append((seeds, result))
        seed += 4 * SIZE
print(good, 'programs agreed; next seed', seed)
for s, result in bad: print(f'seeds {s}: {result}')
sys.exit(bool(bad))
