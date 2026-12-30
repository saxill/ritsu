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
def number(s):
    n = int(s)
    if abs(n) >= 2 ** 63: raise ValueError(s)
    return n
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
        # What is outside a "parallel for": it can be read, but not changed.
        self.frozen, self.inside = set(), 0
        # Lines outside all functions, which every function can read.
        self.constants = {}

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
        fs = [f for f in self.funcs or [] if f[2] == ty and (self.tried or not f[3])]
        if fs and d < 3 and r.random() < 0.3:
            f = r.choice(fs)
            args = [self.given(scope, t, d + 1) for t in f[1]]
            return (f'{f[0]}({", ".join(a for a, _ in args)})', f'{f[0]}({", ".join(f"c({b})" for _, b in args)})')
        if ty not in ('int', 'str') and d < 3 and r.random() < 0.08:
            # To JSON and back.
            a = self.expr(scope, ty, d + 1); return f'(({a[0]} -> str) -> {ty})', f'c({a[1]})'
        if ty == 'int':
            k = r.randrange(7) if d < 3 else 0
            if k == 1:
                a = self.expr(scope, r.choice(['list[str]', 'str', 'list[P]']), d + 1); return f'len({a[0]})', f'len({a[1]})'
            if k == 2:
                a = self.expr(scope, 'P', d + 1); return f'{self.wrap(a[0])}.n', f'{a[1]}.n'
            if k == 3:
                a, b = self.expr(scope, 'int', d + 1), self.expr(scope, 'int', d + 1); return f'({a[0]} + {b[0]})', f'({a[1]} + {b[1]})'
            if k == 4:
                a, b = self.expr(scope, 'int', d + 1), self.expr(scope, 'int', d + 1); o = r.choice('&|^'); return f'({a[0]} {o} {b[0]})', f'({a[1]} {o} {b[1]})'
            if k == 5:
                a, n = self.expr(scope, 'int', d + 1), r.randrange(70); o = f'>> {n}' if r.random() < 0.5 else f'& 255) << {n % 9}'
                return (f'(({a[0]} {o})', f'(({a[1]} {o})') if '&' in o else (f'({a[0]} {o})', f'({a[1]} {o})')
            if k == 6:
                three = [self.expr(scope, 'int', d + 1) for _ in range(3)]; f = r.choice(['max', 'min'])
                return tuple(f'{f}({", ".join(t[i] for t in three)})' for i in (0, 1))
            n = str(r.randrange(9)); return n, n
        if ty == 'str':
            k = r.randrange(7) if d < 3 else 0
            if k in (1, 2):
                a, b = self.expr(scope, 'str', d + 1), self.expr(scope, 'str', d + 1); return f'({a[0]} + {b[0]})', f'({a[1]} + {b[1]})'
            if k == 3:
                a = self.expr(scope, 'P', d + 1); return f'{a[0]}.t', f'{a[1]}.t'
            if k == 4:
                a = self.expr(scope, 'int', d + 1); return f'({a[0]} -> str)', f'str({a[1]})'
            if k == 5:
                a = self.expr(scope, 'list[str]', d + 1); return f'{a[0]}.join("-")', f'"-".join({a[1]})'
            if k == 6:
                a = self.expr(scope, 'str', d + 1); return f'reverse({a[0]})', f'({a[1]})[::-1]'
            s = r.choice(['"a"', '"bc"', '""', '"xyz"']); return s, s
        if ty == 'P':
            if d < 3 and self.funcs is not None and r.random() < 0.35:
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
        if self.r.random() < 0.2:
            x, y, z = [self.expr(scope, 'int', 3) for _ in range(3)]; o, u = [self.r.choice(['<', '<=', '==', '>']) for _ in range(2)]
            if '(' not in y[0]: return f'{x[0]} {o} {y[0]} {u} {z[0]}', f'{x[1]} {o} {y[1]} {u} {z[1]}'
        return f'{a[0]} == {b[0]}', f'{a[1]} == {b[1]}'

    def put(self, ind, a, b):
        self.rit.append('    ' * ind + a + '\n'); self.py.append('    ' * ind + b + '\n')

    def block(self, scope, ind, n, loop, ret, fixed):
        """fixed: loop variables, which can't be changed in place."""
        for _ in range(n):
            self.stmt(scope, ind, loop, ret, fixed)

    def stmt(self, scope, ind, loop, ret, fixed):
        r, k = self.r, self.r.randrange(28)
        own = {n: t for n, t in scope.items() if n not in self.frozen}
        free = {n: t for n, t in own.items() if n not in fixed}
        if k < 3:
            ty = r.choice(TYPES); a = self.expr(scope, ty); v = self.name()
            self.put(ind, f'{v} = {a[0]}', f'{v} = c({a[1]})'); scope[v] = ty
        elif k < 6 and own:
            v = r.choice(list(own)); a = self.expr(scope, scope[v])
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
            self.put(ind + 1, f'tick{self.inside} = 1', 'tick = 1')
            self.block(inner, ind + 1, r.randrange(1, 5), True, ret, f2)
            if r.random() < 0.3 and v in f2:
                # Read the list for the last time while its item is still in use.
                c = self.cond(inner); self.put(ind + 1, f'if {c[0]}:', f'if {c[1]}:')
                self.put(ind + 2, f'print({a[0]})', f'out({a[1]})'); self.put(ind + 2, f'print({v})', f'out({v})')
                self.put(ind + 2, 'break', 'break')
        elif k == 15 and loop:
            c = self.cond(scope); self.put(ind, f'if {c[0]}:', f'if {c[1]}:')
            w = r.choice(['break', 'continue']) if loop is True else 'continue'; self.put(ind + 1, w, w)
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
        elif k in (21, 22) and ind < 4 and self.inside < 2:
            self.rounds(scope, ind, free)
        elif k == 23 and scope:
            lines = []
            for _ in range(r.randrange(1, 4)):
                ty = r.choice(TYPES); lines.append((self.name(), ty, self.expr(scope, ty)))
            self.put(ind, 'parallel:', 'if True:')
            for v, ty, a in lines: self.put(ind + 1, f'{v} = {a[0]}', f'{v} = c({a[1]})')
            scope.update((v, ty) for v, ty, _ in lines)

        elif k == 24 and own:
            names = r.sample(list(own), min(len(own), r.randrange(1, 4))); values = [self.expr(scope, scope[n]) for n in names]
            if len(names) > 1: self.put(ind, f'{", ".join(names)} = {", ".join(a for a, _ in values)}', f'{", ".join(names)} = {", ".join(f"c({b})" for _, b in values)}')
        elif k == 25:
            ty = r.choice(['list[str]', 'list[P]', 'list[list[str]]']); v = self.pick(free, ty)
            if v and r.random() < 0.6: self.put(ind, f'if len({v}) > 1: {v}[0], {v}[1] = {v}[1], {v}[0]', f'if len({v}) > 1: {v}[0], {v}[1] = {v}[1], {v}[0]')
            elif v:
                a, b = self.name(), self.name(); scope[a] = scope[b] = ty[5:-1]; x, y = [self.expr(scope, ty[5:-1], 2) for _ in range(2)]
                del scope[a], scope[b]
                if a in x[0] + y[0] or b in x[0] + y[0]: return
                self.put(ind, f'{a}, {b} = [{x[0]}, {y[0]}]', f'{a}, {b} = c({x[1]}), c({y[1]})'); scope[a] = scope[b] = ty[5:-1]
        elif k in (26, 27) and ind < 3:
            i, v, inner = self.name(), self.pick(scope, r.choice(['list[str]', 'list[P]', 'list[list[str]]'])), dict(scope)
            down = v and r.random() < 0.6
            step = r.choice([-1, -1, -2, 3]) if down else r.choice([-3, -2, -1, 1, 2, 5])
            over = f'range(len({v}) - 1, -1, {step})' if down else f'range({r.randrange(-9, 10)}, {r.randrange(-9, 10)}, {step})'
            word = r.choice(['', 'parallel ']) if self.inside < 2 and not loop else ''
            self.put(ind, f'{word}for {i} in {over}:', f'for {i} in {over}:'); inner[i] = 'int'
            outside = self.frozen
            if down: self.frozen = outside | {v}
            if word: self.frozen = set(scope); self.inside += 1
            if down: self.put(ind + 1, f'print({i}, {v}[{i}])', f'out({i}, {v}[{i}])')
            else: self.put(ind + 1, f'print({i})', f'out({i})')
            # Changing the list here could make a later position wrong.
            self.block(inner, ind + 1, r.randrange(3), 'round' if word else True, None if word else ret, fixed)
            self.frozen = outside; self.inside -= bool(word)

    def rounds(self, scope, ind, own):
        """A "parallel for". What its rounds add to only gets that once all are done."""
        r = self.r
        v, i, inner = self.name(), None, dict(scope)
        added = [n for n, t in own.items() if t in ('int', 'str') or t[:4] == 'list']
        added = r.sample(added, min(len(added), r.randrange(3)))
        for n in added: del inner[n]
        ty = r.choice(['list[str]', 'list[P]', 'list[list[str]]']); a = self.expr(inner, ty, 1)
        if r.random() < 0.3:
            n = r.choice([0, 1, 3, 9, 300]) if ind < 2 and not self.inside else 3
            over, f2 = (f'range({n})', f'range({n})'), set(); inner[v] = 'int'; names = v, v
        else:
            over, f2 = a, {v}; inner[v] = ty[5:-1]; names = v, v
            if r.random() < 0.4: i = self.name(); inner[i] = 'int'; names = f'{i}, {v}', f'({i}, {v})'; over = a[0], f'enumerate(c({a[1]}))'
        for n in added: self.py.append('    ' * ind + f'n{n} = ' + {'int': '0', 'str': '""'}.get(own[n], '[]') + '\n')
        self.put(ind, f'parallel for {names[0]} in {over[0]}:', f'for {names[1]} in {over[1]}:')
        outside = self.frozen; self.frozen = set(scope); self.inside += 1
        for part in range(2):
            self.block(inner, ind + 1, r.randrange(1, 4), 'round', None, f2)
            for n in added:
                t = own[n]; w = self.expr(inner, t[5:-1] if t[:4] == 'list' else t, 1)
                if t[:4] == 'list' and r.random() < 0.7: self.put(ind + 1, f'{n}.add({w[0]})', f'n{n}.append(c({w[1]}))')
                elif t[:4] == 'list': self.put(ind + 1, f'{n} += [{w[0]}]', f'n{n} = n{n} + [c({w[1]})]')
                elif t == 'int' and r.random() < 0.3: self.put(ind + 1, f'{n} -= {w[0]}', f'n{n} -= {w[1]}')
                else: self.put(ind + 1, f'{n} += {w[0]}', f'n{n} += {w[1]}')
            if self.tried and r.random() < 0.3: self.risk(inner, ind + 1, f2)
        self.put(ind + 1, 'print(3)', 'print(3)')
        self.frozen = outside; self.inside -= 1
        for n in added: self.py.append('    ' * ind + f'{n} = {n} + n{n}\n')

    def risk(self, scope, ind, fixed):
        """A line that may fail, with something already done by then."""
        r, k = self.r, self.r.randrange(5)
        free = {n: t for n, t in scope.items() if n not in fixed and n not in self.frozen}
        v, n = self.pick(free, r.choice(['list[str]', 'list[P]', 'list[list[str]]'])), r.randrange(-1, 3)
        if k == 0 or not v:
            a = self.expr(scope, 'str'); w = self.name(); scope[w] = 'int'
            self.put(ind, f'{w} = ({a[0]} -> int)', f'{w} = number({a[1]})')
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
        # Nothing here may call one of the program's own functions.
        self.funcs = None
        for i in range(self.r.randrange(4)):
            ty = self.r.choice(TYPES); a = self.expr(self.constants, ty); name = f'C{self.seed}_{i}'
            self.put(0, f'{name} = {a[0]}', f'{name} = c({a[1]})'); self.constants[name] = ty
        self.funcs = []; self.frozen = set(self.constants)
        for i in range(self.r.randrange(1, 4)):
            f = f'f{self.seed}_{i}'
            params = [(self.name(), self.r.choice(TYPES)) for _ in range(self.r.randrange(1, 4))]; ret = self.r.choice(TYPES)
            self.put(0, f'func {f}({", ".join(f"{n} is {t}" for n, t in params)}) -> {ret}:', f'def {f}({", ".join(n for n, _ in params)}):')
            self.tried = int(self.r.random() < 0.4); risky = self.tried > 0
            scope = {**self.constants, **dict(params)}; self.block(scope, 1, self.r.randrange(1, 7), False, ret, set())
            a = self.given(scope, ret, 0); self.put(1, f'return {a[0]}', f'return c({a[1]})')
            self.funcs.append((f, [t for _, t in params], ret, risky)); self.tried = 0
        self.put(0, f'func main{self.seed}():', f'def main{self.seed}():')
        self.put(1, f'print("seed", {self.seed})', f'print("seed", {self.seed})')
        scope = dict(self.constants)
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


def leaks(said):
    """How much is made depends on when parallel work hears of a failure, but all of it must be freed."""
    m = said.split()
    return len(m) != 5 or m[1] != m[3]


def run(seeds):
    rit, py = whole(seeds)
    base = os.path.join(folder, f's{seeds[0]}_{len(seeds)}')
    exe = base + ('.exe' if os.name == 'nt' else '')
    if seeds[0] % (2 * SIZE) >= SIZE:
        # The same in two files, where one only starts what is in the other.
        part = os.path.basename(base) + '_part'
        open(base + '_part.rit', 'w').write(rit.split('\nmain')[0] + '\n')
        rit = f'import {part}\n' + ''.join(f'{part}.main{s}()\n' for s in seeds)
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
            # Once more the way people run it, with memory being used again.
            plain = subprocess.run([exe], capture_output=True, text=True, timeout=60, env={**env, 'RITSU_MEMORY': 'pool'}) if got else None
            if got is None: result = 'too slow'
            elif got.returncode: result = f'exit {got.returncode}: {got.stderr[:300]}'
            elif got.stdout != want.stdout: result = 'different output'
            elif plain.returncode or plain.stdout != want.stdout: result = f'different when memory is used again: {plain.returncode} {plain.stderr[:200]}'
            elif leaks(got.stderr) or leaks(plain.stderr): result = 'leak: ' + got.stderr + plain.stderr
            else: result = 'ok'
    for end in ['', '.exe', '.rit', '.py', '_part.rit']:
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
