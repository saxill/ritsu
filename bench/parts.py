"""Time one kind of work at a time, in Ritsu, Rust and Go.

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
        '', 'let mut t = 0; for _ in 0..20 { let mut s = String::new(); for _ in 0..bb(2000000) { s += "ab"; } t += s.chars().count(); } println!("{t}");'),
}

GO_CITY = 'type City struct {\n\tname string\n\ttemp int\n}\n'
GO_MAKE = 'cities := []City{}\nseed := 7\nfor i := 0; i < N; i++ {\n\tseed = (seed*1103515 + 12345) % 2147483648\n\tcities = append(cities, City{"city " + strconv.Itoa(i), seed % 1000})\n}\n'
# The same parts in Go: what is above main, and what is in it.
GO = {
    'remainder': ('func prime(n int) bool {\n\tfor d := 2; d*d <= n; d++ {\n\t\tif n%d == 0 {\n\t\t\treturn false\n\t\t}\n\t}\n\treturn true\n}\n',
        'c := 0\nfor n := 2; n < 2000000; n++ {\n\tif prime(n) {\n\t\tc++\n\t}\n}\nfmt.Println(c)\n'),
    'calls': ('func fib(n int) int {\n\tif n < 2 {\n\t\treturn n\n\t}\n\treturn fib(n-1) + fib(n-2)\n}\n', 'fmt.Println(fib(39))\n'),
    'small functions': ('func bump(x, y int) int {\n\tif x > y {\n\t\treturn x - y\n\t}\n\treturn x + 3\n}\n',
        't := 1\nfor i := 0; i < 500000000; i++ {\n\tt = bump(t, i%7)\n}\nfmt.Println(t)\n'),
    'floats': ('', 'x, y := 0.0, 1.0\nfor i := 0; i < 300000000; i++ {\n\tx = x*0.5 + y\n\ty = y*0.999 + 0.001\n}\nfmt.Println(x)\n'),
    'make records': (GO_CITY, GO_MAKE.replace('N', '2000000') + 'fmt.Println(len(cities))\n'),
    'read records': (GO_CITY, GO_MAKE.replace('N', '200000') + 's := 0\nfor r := 0; r < 300; r++ {\n\tfor _, c := range cities {\n\t\tif c.temp > 500 {\n\t\t\ts += c.temp + utf8.RuneCountInString(c.name)\n\t\t}\n\t}\n}\nfmt.Println(s)\n'),
    'sort': (GO_CITY, GO_MAKE.replace('N', '300000') + 't := 0\nfor r := 0; r < 10; r++ {\n\tx := slices.Clone(cities)\n\tslices.SortStableFunc(x, func(a, b City) int { return cmp.Compare(a.temp, b.temp) })\n\tt += x[r].temp\n}\nfmt.Println(t)\n'),
    'add to list': ('', 't := 0\nfor r := 0; r < 20; r++ {\n\txs := []int{}\n\tfor i := 0; i < 5000000; i++ {\n\t\txs = append(xs, i)\n\t}\n\tt += len(xs)\n}\nfmt.Println(t)\n'),
    'read list': ('', 'xs := []int{}\nfor i := 0; i < 1000000; i++ {\n\txs = append(xs, i%1000)\n}\nt := 0\nfor r := 0; r < 300; r++ {\n\tfor _, x := range xs {\n\t\tt += x\n\t}\n}\nfmt.Println(t)\n'),
    'positions': ('', 'xs := []int{}\nfor i := 0; i < 1000; i++ {\n\txs = append(xs, (i*7919)%1000)\n}\nfor r := 0; r < 300; r++ {\n\tfor i := 0; i < len(xs); i++ {\n\t\tfor j := 1; j < len(xs)-i; j++ {\n\t\t\tif xs[j-1] > xs[j] {\n\t\t\t\ta := xs[j]\n\t\t\t\txs[j] = xs[j-1]\n\t\t\t\txs[j-1] = a\n\t\t\t}\n\t\t}\n\t}\n\txs[r] = 5000 - r\n}\nfmt.Println(xs[0], xs[len(xs)-1])\n'),
    'grow text': ('', 't := 0\nfor r := 0; r < 20; r++ {\n\tvar s strings.Builder\n\tfor i := 0; i < 2000000; i++ {\n\t\ts.WriteString("ab")\n\t}\n\tt += utf8.RuneCountInString(s.String())\n}\nfmt.Println(t)\n'),
}
IMPORTS = {'fmt.': 'fmt', 'strconv.': 'strconv', 'strings.': 'strings', 'utf8.': 'unicode/utf8', 'slices.': 'slices', 'cmp.': 'cmp'}


def go_source(name):
    top, body = GO[name]
    used = ''.join(f'\t"{path}"\n' for mark, path in IMPORTS.items() if mark in top + body)
    return f'package main\n\nimport (\n{used})\n\n{top}\nfunc main() {{\n{body}}}\n'


def same(a, b):
    """The same words, with numbers compared as numbers: Go writes 2.0 as 2."""
    def word(w):
        try:
            return float(w)
        except ValueError:
            return w
    return [word(w) for w in a.split()] == [word(w) for w in b.split()]


ritsu, folder = sys.argv[1:3]
folder = os.path.abspath(folder)
os.makedirs(folder, exist_ok=True)
def best(cmd):
    times = []
    for _ in range(3):
        s = time.perf_counter(); p = subprocess.run(cmd, capture_output=True, text=True); times.append(time.perf_counter() - s)
        assert p.returncode == 0, p.stderr
    return min(times), p.stdout
env = dict(os.environ, GOCACHE=os.path.join(folder, 'gocache'), GOTOOLCHAIN='local', GOPROXY='off', GOFLAGS='')
print(f'{"":16}{"ritsu":>7}{"rust":>7}{"go":>7}   ritsu / rust   ritsu / go')
for name, (top, body, top_rs, body_rs) in PARTS.items():
    base = os.path.join(folder, re.sub(' ', '_', name)); rust = base + '_rust'
    open(base + '.ri', 'w').write(top + body)
    subprocess.run([ritsu, 'build', base + '.ri', '-o', base], check=True)
    if not os.path.exists(rust):
        open(base + '.rs', 'w').write(f'use std::hint::black_box as bb;\n{top_rs}\nfn main() {{ {body_rs} }}\n')
        subprocess.run(['rustc', '-C', 'opt-level=3', '-C', 'overflow-checks=on', '-A', 'warnings', base + '.rs', '-o', rust], check=True, stderr=subprocess.DEVNULL)
    go = base + '_go'
    open(go + '.go', 'w').write(go_source(name))
    subprocess.run(['go', 'build', '-o', go, go + '.go'], check=True, env=env)
    for new in (base, rust, go):  # the first run of a new program is slower on a Mac
        subprocess.run([new], check=True, capture_output=True)
    (a, out), (b, out_rs), (c, out_go) = best([base]), best([rust]), best([go])
    assert same(out, out_rs) and same(out, out_go), (name, out, out_rs, out_go)
    print(f'{name:16}{a:7.2f}{b:7.2f}{c:7.2f}   {a / b:12.2f}   {a / c:10.2f}', flush=True)
