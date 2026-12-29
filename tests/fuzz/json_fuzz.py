"""Damage JSON at random and check that Ritsu and Python agree on whether it
can be read, and on what it says.

usage: json_fuzz.py <ritsu> <folder> <seconds> <first seed>
"""
import json, os, random, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

ritsu, folder, seconds, seed = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
os.makedirs(folder, exist_ok=True)
source, exe = os.path.join(folder, 'j.rit'), os.path.join(folder, 'j.exe')
open(source, 'w').write('group P(n is int, t is str, k is list[P], f is float, b is bool)\nprint((env("DATA") -> list[P]) -> str)\n')
subprocess.run([ritsu, 'build', source, '-o', exe], check=True)
TEXTS = ['', 'a', 'é', '🙂', 'a"b', 'x\\y', '\n\t', '/', '\u0001', '"]}', 'n', 'null']


def value(r, d=0):
    p = {'n': r.choice([0, -1, 7, 2**62, -2**63]), 't': r.choice(TEXTS), 'k': [value(r, d + 1) for _ in range(r.randrange(3) if d < 3 else 0)],
         'f': r.choice([0.5, -2.25, 1e300, 3, -0.0, 1e-7]), 'b': r.random() < 0.5}
    if r.random() < 0.3: p[r.choice(['x', '', 'é'])] = r.choice([None, 1, [[], {}], {'a': [True]}, 'z'])
    items = list(p.items()); r.shuffle(items)
    return dict(items)


def fits(v):
    """What the program should print, or None if the data does not fit P."""
    if not isinstance(v, list): return None
    out = []
    for p in v:
        if not isinstance(p, dict): return None
        n, t, k, f, b = (p.get(x) for x in 'ntkfb')
        if isinstance(n, float) and n == n and abs(n) < 9e15 and n == int(n): n = int(n)
        if type(n) is not int or not -2**63 <= n < 2**63 or type(t) is not str or type(b) is not bool or type(f) not in (int, float) or abs(f) > 1.7976931348623157e308: return None
        k = fits(k)
        if k is None: return None
        t = ''.join('\ufffd' if '\ud800' <= c <= '\udfff' else c for c in t)
        out.append({'n': n, 't': t, 'k': k, 'f': float(f), 'b': b})
    return out


def refuse(_): raise ValueError


class Twice(Exception): pass


def once(pairs):
    """The same name twice: JSON does not say what that means, so there is no right answer."""
    if len({name for name, _ in pairs}) < len(pairs): raise Twice
    return dict(pairs)


def one(seed):
    r = random.Random(seed)
    text = json.dumps([value(r) for _ in range(r.randrange(3))], ensure_ascii=r.random() < 0.5, indent=r.choice([None, 1]))
    for _ in range(r.choice([0, 1, 1, 2])):
        if not text: break
        i, j = r.randrange(len(text)), r.randrange(len(text)); k = r.randrange(4)
        if k == 0: text = text[:i] + text[i + 1:]
        elif k == 1: text = text[:i] + text[j] + text[i:]
        elif k == 2: text = text[:i] + r.choice('{}[]",:\\u0e-.tn ') + text[i + 1:]
        else: text = text[:i]
    try: want = fits(json.loads(text, parse_constant=refuse, strict=False, object_pairs_hook=once))
    except Twice: return seed, None, text
    except (ValueError, RecursionError): want = None
    got = subprocess.run([exe], capture_output=True, timeout=20, env={**os.environ, 'DATA': text})
    out, err = got.stdout.decode('utf-8'), got.stderr.decode('utf-8', 'replace')
    if got.returncode not in (0, 1): return seed, f'exit {got.returncode}: {err[:200]}', text
    if want is None: return seed, None if got.returncode and err.startswith('line 2: ') else 'should have been refused', text
    if got.returncode: return seed, f'should have been read: {err[:200]}', text
    return seed, None if json.loads(out, strict=False) == want else f'different: {out[:200]}', text


stop, count, bad = time.time() + seconds, 0, []
with ThreadPoolExecutor(4) as pool:
    while time.time() < stop and len(bad) < 5:
        for s, wrong, text in pool.map(one, range(seed, seed + 400)):
            count += 1
            if wrong: bad.append((s, wrong, text))
        seed += 400
print(count - len(bad), 'JSON texts agreed; next seed', seed)
for s, wrong, text in bad[:6]: print(f'seed {s}: {wrong}\n   {text[:300]!r}')
sys.exit(bool(bad))
