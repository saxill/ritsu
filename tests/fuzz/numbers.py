"""Random programs about positions, loops and big numbers, in Ritsu and Python.

This is what the optimizer changes: it leaves out checks that it has proved can
not fail. So these programs often go wrong on purpose. Ritsu has to stop at the
same line as Python, after printing the same things.

usage: numbers.py <ritsu> <folder> <seconds> <first seed>
"""
import os, random, re, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

HEAD_PY = '''class Stop(Exception): pass
def k(x):
    if not -2**63 <= x < 2**63: raise Stop
    return x
def fd(a, b):
    if b == 0: raise Stop
    return k(a // b)
def md(a, b):
    if b == 0: raise Stop
    return a % b
def at(xs, i):
    if not -len(xs) <= i < len(xs): raise Stop
    return xs[i]
def put(xs, i, v):
    if not -len(xs) <= i < len(xs): raise Stop
    xs[i] = v
def shift(a, b, left):
    if b < 0: raise Stop
    return a >> b if not left else k(a << b if a else 0) if b < 200 or not a else k(2 ** 99)
def steps_of(a, b, c):
    if c == 0: raise Stop
    return range(a, b, c)
def pop(xs):
    if not xs: raise Stop
    return xs.pop()
def out(*xs): print(*xs, flush=False)
'''
HEAD_RIT = 'group G(n is int, xs is list[int])\n'
STEPS = 3000


class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed); self.seed = seed; self.rit, self.py, self.count = [], [], 0

    def name(self, letter):
        self.count += 1; return f'{letter}{self.count}'

    def put(self, ind, a, b=None):
        self.rit.append('    ' * ind + a); self.py.append('    ' * ind + (b or a))

    def lists(self, s): return [n for n, t in s.items() if t == 'list'] + [n + '.xs' for n, t in s.items() if t == 'group']

    def num(self, s, d=0):
        r = self.r; k = r.random()
        ints = [n for n, t in s.items() if t in ('int', 'loop')]
        if ints and k < 0.45: v = r.choice(ints); return v, v
        if d > 2 or k < 0.55: v = str(r.choice([2**62, 2**63 - 1, -2**62]) if r.random() < 0.04 else r.choice([0, 1, 1, 2, 3, 5, 9, 100])); return v, v
        ls = self.lists(s)
        if ls and k < 0.68: x = r.choice(ls); return f'len({x})', f'len({x})'
        if ls and k < 0.76:
            x, i = r.choice(ls), self.num(s, d + 1); return f'{x}[{i[0]}]', f'at({x}, {i[1]})'
        if ls and k < 0.78: x = r.choice(ls); return f'{x}.pop()', f'pop({x})'
        a, b = self.num(s, d + 1), self.num(s, d + 1); op = r.choice(['+', '+', '-', '-', '-', '*', '//', '%', '%', 'max', 'min', 'neg', '&', '&', '|', '^', '<<', '>>', '>>', 'max3'])
        if op in ('<<', '>>'): return f'({a[0]} {op} {b[0]})', f'shift({a[1]}, {b[1]}, {op == "<<"})'
        if op == 'max3': c = self.num(s, d + 1); f = r.choice(['max', 'min']); return f'{f}({a[0]}, {b[0]}, {c[0]})', f'{f}({a[1]}, {b[1]}, {c[1]})'
        if op == 'neg': return f'(-{a[0]})', f'k(-{a[1]})'
        if op in ('max', 'min'): return f'{op}({a[0]}, {b[0]})', f'{op}({a[1]}, {b[1]})'
        if op == '//': return f'({a[0]} // {b[0]})', f'fd({a[1]}, {b[1]})'
        if op == '%': return f'({a[0]} % {b[0]})', f'md({a[1]}, {b[1]})'
        return f'({a[0]} {op} {b[0]})', f'k({a[1]} {op} {b[1]})'

    def near(self, s):
        """A position that is often just inside or just outside a list."""
        r = self.r; ints = [n for n, t in s.items() if t in ('int', 'loop')]; ls = self.lists(s)
        v = r.choice(ints) if ints and r.random() < 0.8 else f'len({r.choice(ls)})' if ls else '1'
        k = r.randrange(7)
        if k < 3: return v, v
        if k < 6: c = r.randrange(1, 3); op = r.choice('+-'); return f'({v} {op} {c})', f'k({v} {op} {c})'
        return self.num(s, 1)

    def cond(self, s, d=0):
        r = self.r; k = r.random()
        if d < 2 and k < 0.3:
            a, b = self.cond(s, d + 1), self.cond(s, d + 1); w = r.choice(['and', 'and', 'or']); return f'({a[0]} {w} {b[0]})', f'({a[1]} {w} {b[1]})'
        if d < 2 and k < 0.36: a = self.cond(s, d + 1); return f'not ({a[0]})', f'not ({a[1]})'
        a, b = self.near(s), self.near(s) if r.random() < 0.6 else self.num(s, 2); op = r.choice(['<', '<', '<=', '>', '>=', '==', '!='])
        return f'{a[0]} {op} {b[0]}', f'{a[1]} {op} {b[1]}'

    def block(self, s, ind, n, loop):
        for _ in range(n): self.stmt(s, ind, loop)

    def stmt(self, s, ind, loop):
        r = self.r; k = r.randrange(22); ls = self.lists(s); ints = [n for n, t in s.items() if t == 'int']
        if k < 2: v, e = self.name('v'), self.num(s); self.put(ind, f'{v} = {e[0]}', f'{v} = {e[1]}'); s[v] = 'int'
        elif k < 4 and ints: v, e = r.choice(ints), self.num(s); self.put(ind, f'{v} = {e[0]}', f'{v} = {e[1]}')
        elif k < 6 and ints: v = r.choice(ints); c = r.choice(['1', '1', '2']); op = r.choice('+-'); self.put(ind, f'{v} {op}= {c}', f'{v} = k({v} {op} {c})')
        elif k == 6:
            v = self.name('x'); items = ', '.join(str(r.randrange(9)) for _ in range(r.randrange(1, 7))); self.put(ind, f'{v} = [{items}]'); s[v] = 'list'
        elif k == 7 and ls:
            v, x = self.name('g'), r.choice(ls); self.put(ind, f'{v} = G(1, {x})', f'{v} = G(1, list({x}))'); s[v] = 'group'
        elif k == 8 and ls:
            x, y = r.choice(ls), r.choice(ls); self.put(ind, f'{x} = {y}', f'{x} = list({y})')
        elif k == 9 and ls: x, e = r.choice(ls), self.num(s); self.put(ind, f'{x}.add({e[0]})', f'{x}.append({e[1]})')
        elif k == 10 and ls: x = r.choice(ls); self.put(ind, f'{x}.pop()', f'pop({x})')
        elif k < 14 and ls:
            x, i, e = r.choice(ls), self.near(s), self.num(s, 1); self.put(ind, f'{x}[{i[0]}] = {e[0]}', f't = {e[1]}; put({x}, {i[1]}, t)')
        elif k < 16 and ls and ind < 5:
            # The usual ways to go through a list, sometimes with something that spoils it.
            x, v = r.choice(ls), self.name('i'); lo = r.choice(['0', '0', '1', '2']); hi = r.choice(['', '', '', ' - 1', ' + 1'])
            self.put(ind, f'for {v} in range({lo}, len({x}){hi}):'); t = dict(s); t[v] = 'loop'
            self.put(ind + 1, 'steps.add(1)', 'steps.append(1)'); self.put(ind + 1, f'if len(steps) > {STEPS}:'); self.put(ind + 2, 'break')
            if r.random() < 0.6: self.block(t, ind + 1, 1, True)
            back = r.choice(['', '', f' - {lo}', ' - 1', ' + 1']); self.put(ind + 1, f'print({x}[{v}{back}])', f'out(at({x}, {v}{back}))')
            if r.random() < 0.5: self.put(ind + 1, f'{x}[{v}] = {x}[{v}{back}] % 7', f't = md(at({x}, {v}{back}), 7); put({x}, {v}, t)')
            if r.random() < 0.5: self.block(t, ind + 1, 1, True)
        elif k == 16 and ls and ind < 5:
            x, v = r.choice(ls), self.name('v'); up = r.random() < 0.6
            self.put(ind, f'{v} = 0' if up else f'{v} = len({x}) - 1'); s[v] = 'int'
            self.put(ind, f'while {v} < len({x}) and len(steps) < {STEPS}:' if up else f'while {v} >= 0 and len(steps) < {STEPS}:')
            self.put(ind + 1, 'steps.add(1)', 'steps.append(1)')
            if r.random() < 0.5: self.block(dict(s), ind + 1, 1, True)
            self.put(ind + 1, f'print({x}[{v}])', f'out(at({x}, {v}))')
            if r.random() < 0.3: self.block(dict(s), ind + 1, 1, False)
            self.put(ind + 1, f'{v} {"+" if up else "-"}= 1', f'{v} = k({v} {"+" if up else "-"} 1)')
        elif k < 18 and ls:
            x, i = r.choice(ls), self.near(s); self.put(ind, f'print({x}[{i[0]}])', f'out(at({x}, {i[1]}))')
        elif k == 18 and ind < 5:
            c = self.cond(s); self.put(ind, f'if {c[0]}:', f'if {c[1]}:'); self.block(dict(s), ind + 1, r.randrange(1, 4), loop)
            self.put(ind + 1, 'print(1)', 'out(1)')
            if r.random() < 0.5: self.put(ind, 'else:'); self.block(dict(s), ind + 1, r.randrange(1, 3), loop); self.put(ind + 1, 'print(2)', 'out(2)')
        elif k < 21 and ind < 5:
            v = self.name('i'); a = self.near(s) if r.random() < 0.4 else ('0', '0'); b = self.near(s)
            c = self.near(s) if r.random() < 0.3 else (r.choice(['1', '2', '3', '-1', '-1', '-2']),) * 2
            if not re.search('[a-z]', c[0]) and c[0] not in ('2', '3', '-1', '-2'): c = ('1', '1')
            if r.random() < 0.5: self.put(ind, f'for {v} in range({a[0]}, {b[0]}):', f'for {v} in range({a[1]}, {b[1]}):')
            elif c[0][0] == '-' and ls and r.random() < 0.7:
                x = r.choice(ls); lo = r.choice(['-1', '-1', '0', '-2']); self.put(ind, f'for {v} in range(len({x}) - 1, {lo}, {c[0]}):')
                self.put(ind + 1, f'if len(steps) % 3 > 0: print({x}[{v}])', f'if len(steps) % 3 > 0: out(at({x}, {v}))')
            else: self.put(ind, f'for {v} in range({b[0]}, {a[0]}, {c[0]}):' if c[0][0] == '-' else f'for {v} in range({a[0]}, {b[0]}, {c[0]}):', f'for {v} in steps_of({b[1]}, {a[1]}, {c[1]}):' if c[0][0] == '-' else f'for {v} in steps_of({a[1]}, {b[1]}, {c[1]}):')
            self.put(ind + 1, 'steps.add(1)', 'steps.append(1)'); self.put(ind + 1, f'if len(steps) > {STEPS}:'); self.put(ind + 2, 'break')
            t = dict(s); t[v] = 'loop'; self.block(t, ind + 1, r.randrange(1, 5), True)
        elif k == 21 and r.random() < 0.6 and ind < 5:
            c = self.cond(s); self.put(ind, f'while len(steps) < {STEPS} and {c[0]}:', f'while len(steps) < {STEPS} and {c[1]}:')
            self.put(ind + 1, 'steps.add(1)', 'steps.append(1)'); self.block(dict(s), ind + 1, r.randrange(1, 5), True)
        elif loop: c = self.cond(s); self.put(ind, f'if {c[0]}:', f'if {c[1]}:'); self.put(ind + 1, r.choice(['break', 'continue']))
        else: e = self.num(s); self.put(ind, f'print({e[0]})', f'out({e[1]})')

    def program(self):
        """A function that stops the whole program is no use in a batch, so each
        program is one run. The seed says which one to run."""
        f = f'run{self.seed}'
        self.put(0, f'func {f}(a is int, b is int, p is list[int]):', f'def {f}(a, b, p):')
        self.put(1, 'steps = [0]')
        s = {'a': 'int', 'b': 'int', 'p': 'list'}
        self.block(s, 1, self.r.randrange(4, 14), False)
        for v, t in s.items():
            if self.r.random() < 0.5: self.put(1, f'print({v}.xs)' if t == 'group' else f'print({v})', f'out({v}.xs)' if t == 'group' else f'out({v})')
        self.put(1, 'print("end")', 'out("end")')
        return self.rit, self.py


def batch(first):
    seeds = list(range(first, first + SIZE)); made = [Gen(s).program() for s in seeds]
    rit = HEAD_RIT + ''.join('\n'.join(a) + '\n' for a, _ in made); py = HEAD_PY + 'class G:\n    def __init__(s, n, xs): s.n, s.xs = n, xs\n' + ''.join('\n'.join(b) + '\n' for _, b in made)
    rit += 'which = env("SEED") -> int\n'; line = {}
    calls = []
    for s in seeds:
        r = random.Random(s * 7); args = f'{r.choice([0, 1, 3, -1, 2**63 - 1])}, {r.choice([0, 2, 5, -2, -2**62])}, {[r.randrange(9) for _ in range(r.randrange(1, 6))]}'
        rit += f'if which == {s}:\n    run{s}({args})\n'; calls.append(f'{s}: lambda: run{s}({args})')
    base = os.path.join(folder, f'n{first}'); exe = base + ('.exe' if os.name == 'nt' else '')
    open(base + '.rit', 'w').write(rit)
    built = subprocess.run([ritsu, 'build', base + '.rit', '-o', exe], capture_output=True, text=True)
    if built.returncode: return 0, 0, [(first, 'build: ' + built.stderr[:500])]
    space = {}; exec(py, space); run = eval('{' + ', '.join(calls) + '}', space)
    good, stopped, bad = 0, 0, []
    for s in seeds:
        lines = []; space['out'] = lambda *xs: lines.append(' '.join(map(str, xs))); fault = None
        try: run[s]()
        except space['Stop'] as e:
            t = e.__traceback__; fault = 0
            while t:
                if t.tb_frame.f_code.co_name == f'run{s}': fault = t.tb_lineno - t.tb_frame.f_code.co_firstlineno
                t = t.tb_next
        p = subprocess.run([exe], capture_output=True, text=True, timeout=60, env={**os.environ, 'SEED': str(s), 'MallocScribble': '1'})
        want = ''.join(l + '\n' for l in lines); start = rit[:rit.index(f'func run{s}(')].count('\n') + 1
        if p.stdout != want: bad.append((s, f'different output, {p.returncode} {p.stderr[:200]}'))
        elif fault is None and p.returncode: bad.append((s, f'should not have stopped: {p.stderr[:200]}'))
        elif fault is not None and (p.returncode != 1 or not p.stderr.startswith(f'line {start + fault}: ')): bad.append((s, f'should have stopped at line {start + fault}: {p.returncode} {p.stderr[:200]}'))
        else: good += 1; stopped += fault is not None
    os.remove(exe)
    if not bad: os.remove(base + '.rit')
    return good, stopped, bad


SIZE = 60
ritsu, folder, seconds, seed = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
os.makedirs(folder, exist_ok=True); sys.set_int_max_str_digits(0)
end, good, stopped, bad = time.time() + seconds, 0, 0, []
while time.time() < end and not bad:
    # Python runs the programs in this process, one batch at a time.
    g, t, b = batch(seed); good += g; stopped += t; bad += b; seed += SIZE
print(f'{good} number programs agreed, {stopped} of them stopping on purpose; next seed {seed}')
for s, wrong in bad[:5]: print(f'seed {s}: {wrong}')
sys.exit(bool(bad))
