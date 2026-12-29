"""Time one kind of work at a time, in Ritsu and in Rust.

usage: parts.py <ritsu> <folder>
"""
import os, re, subprocess, sys, time

CITY = 'group City(name is str, temp is int)\n'
CITY_RS = '#[derive(Clone)] struct City { name: String, temp: i64 }\n'
MAKE = 'cities = []\nseed = 7\nfor i in range(N):\n    seed = (seed * 1103515 + 12345) % 2147483648\n    cities.add(City("city " + (i -> str), seed % 1000))\n'
MAKE_RS = 'let mut cities = Vec::new(); let mut seed: i64 = 7; for i in 0..bb(N) { seed = (seed * 1103515 + 12345) % 2147483648; cities.push(City { name: format!("city {i}"), temp: seed % 1000 }); }\n'
PARTS = {
    'remainder': ('', 'func prime(n is int):\n    d = 2\n    while d * d <= n:\n        if n % d == 0:\n            return False\n        d += 1\n    return True\nc = 0\nfor n in range(2, 2000000):\n    if prime(n):\n        c += 1\nprint(c)\n',
        'fn prime(n: i64) -> bool { let mut d = 2; while d * d <= n { if n % d == 0 { return false; } d += 1; } true }', 'let mut c = 0; for n in 2..bb(2000000i64) { if prime(n) { c += 1; } } println!("{c}");'),
    'calls': ('', 'func fib(n is int) -> int:\n    if n < 2:\n        return n\n    return fib(n - 1) + fib(n - 2)\nprint(fib(39))\n',
        'fn fib(n: i64) -> i64 { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }', 'println!("{}", fib(bb(39)));'),
    'small functions': ('', 'func bump(x is int, y is int):\n    if x > y:\n        return x - y\n    return x + 3\nt = 1\nfor i in range(500000000):\n    t = bump(t, i % 7)\nprint(t)\n',
        '#[inline(never)] fn no() {} fn bump(x: i64, y: i64) -> i64 { if x > y { x - y } else { x + 3 } }', 'let mut t = 1; for i in 0..bb(500000000i64) { t = bump(t, i % 7); } println!("{t}");'),
    'floats': ('', 'x = 0.0\ny = 1.0\nfor i in range(300000000):\n    x = x * 0.5 + y\n    y = y * 0.999 + 0.001\nprint(x)\n',
        '', 'let (mut x, mut y) = (0.0f64, 1.0f64); for _ in 0..bb(300000000i64) { x = x * 0.5 + y; y = y * 0.999 + 0.001; } println!("{x:?}");'),
    'make records': (CITY, MAKE.replace('N', '2000000') + 'print(len(cities))\n', CITY_RS, MAKE_RS.replace('N', '2000000i64') + 'println!("{}", cities.len());'),
    'read records': (CITY, MAKE.replace('N', '200000') + 's = 0\nfor r in range(300):\n    for c in cities:\n        if c.temp > 500:\n            s += c.temp + len(c.name)\nprint(s)\n',
        CITY_RS, MAKE_RS.replace('N', '200000i64') + 'let mut s = 0; for _ in 0..300 { for c in bb(&cities) { if c.temp > 500 { s += c.temp + c.name.chars().count() as i64; } } } println!("{s}");'),
    'sort': (CITY, MAKE.replace('N', '300000') + 't = 0\nfor r in range(10):\n    x = sort(cities, by=.temp)\n    t += x[r].temp\nprint(t)\n',
        CITY_RS, MAKE_RS.replace('N', '300000i64') + 'let mut t = 0; for r in 0..10 { let mut x = cities.clone(); x.sort_by_key(|c| c.temp); t += x[r].temp; } println!("{t}");'),
    'add to list': ('', 't = 0\nfor r in range(20):\n    xs = []\n    for i in range(5000000):\n        xs.add(i)\n    t += len(xs)\nprint(t)\n',
        '', 'let mut t = 0; for _ in 0..20 { let mut xs = Vec::new(); for i in 0..bb(5000000i64) { xs.push(i); } t += bb(&xs).len(); } println!("{t}");'),
    'read list': ('', 'xs = []\nfor i in range(1000000):\n    xs.add(i % 1000)\nt = 0\nfor r in range(300):\n    for x in xs:\n        t += x\nprint(t)\n',
        '', 'let mut xs = Vec::new(); for i in 0..bb(1000000i64) { xs.push(i % 1000); } let mut t = 0i64; for _ in 0..300 { for x in bb(&xs) { t += x; } } println!("{t}");'),
    'positions': ('', 'xs = []\nfor i in range(1000):\n    xs.add((i * 7919) % 1000)\nfor r in range(300):\n    for i in range(len(xs)):\n        for j in range(1, len(xs) - i):\n            if xs[j - 1] > xs[j]:\n                a = xs[j]\n                xs[j] = xs[j - 1]\n                xs[j - 1] = a\n    xs[r] = 5000 - r\nprint(xs[0], xs[-1])\n',
        '', 'let mut xs: Vec<i64> = Vec::new(); for i in 0..bb(1000i64) { xs.push((i * 7919) % 1000); } for r in 0..300usize { let n = xs.len(); for i in 0..n { for j in 1..n - i { if xs[j - 1] > xs[j] { let a = xs[j]; xs[j] = xs[j - 1]; xs[j - 1] = a; } } } xs[r] = 5000 - r as i64; } println!("{} {}", xs[0], xs[xs.len() - 1]);'),
    'grow text': ('', 't = 0\nfor r in range(20):\n    s = ""\n    for i in range(2000000):\n        s += "ab"\n    t += len(s)\nprint(t)\n',
        '', 'let mut t = 0; for _ in 0..20 { let mut s = String::new(); for _ in 0..bb(2000000) { s += bb("ab"); } t += s.chars().count(); } println!("{t}");'),
}

ritsu, folder = sys.argv[1:3]
os.makedirs(folder, exist_ok=True)
def best(cmd):
    times = []
    for _ in range(3):
        s = time.perf_counter(); p = subprocess.run(cmd, capture_output=True, text=True); times.append(time.perf_counter() - s)
        assert p.returncode == 0, p.stderr
    return min(times), p.stdout
print(f'{"":16}{"ritsu":>7}{"rust":>7}   ritsu / rust')
for name, (top, body, top_rs, body_rs) in PARTS.items():
    base = os.path.join(folder, re.sub(' ', '_', name)); rust = base + '_rust'
    open(base + '.rit', 'w').write(top + body)
    subprocess.run([ritsu, 'build', base + '.rit', '-o', base], check=True)
    if not os.path.exists(rust):
        open(base + '.rs', 'w').write(f'use std::hint::black_box as bb;\n{top_rs}\nfn main() {{ {body_rs} }}\n')
        subprocess.run(['rustc', '-C', 'opt-level=3', '-C', 'overflow-checks=on', '-A', 'warnings', base + '.rs', '-o', rust], check=True, stderr=subprocess.DEVNULL)
    (a, out), (b, out_rs) = best([base]), best([rust])
    assert out == out_rs, (name, out, out_rs)
    print(f'{name:16}{a:7.2f}{b:7.2f}   {a / b:.2f}')
