"""Damage working programs at random and check that the compiler copes.

It must either build the program or explain what is wrong. It must never crash,
hang, blame itself, or give an explanation without a place.

usage: typos.py <ritsu> <folder> <seconds> <first seed>
"""
import glob, os, random, re, shutil, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

ritsu, folder, seconds, seed = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
os.makedirs(folder, exist_ok=True)
here = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')
read = lambda kind: [open(p, encoding='utf-8').read() for p in sorted(glob.glob(os.path.join(here, *kind)))]
GOOD = read(['programs', '*.rit'])
# Much shorter ones, some of which are made of several files.
SHORT = [s.split('\n=> ')[0] for text in read(['snippets', '*.txt']) for s in text.split('\n---\n') if '\n=> 0' in s and not s.startswith('$')]
PIECE = re.compile(r'\n *|[A-Za-z_]\w*|\d+|"[^"\n]*"|->|[^\w\s]| +')


def damage(r):
    pieces = PIECE.findall(r.choice(GOOD if r.random() < 0.4 else SHORT))
    for _ in range(r.randrange(1, 4)):
        i, j = r.randrange(len(pieces)), r.randrange(len(pieces))
        k = r.randrange(6)
        if k == 0: pieces[i] = ''
        elif k == 1: pieces[i], pieces[j] = pieces[j], pieces[i]
        elif k == 2: pieces.insert(i, pieces[j])
        elif k == 3 and len(pieces[i]) > 1: cut = r.randrange(len(pieces[i])); pieces[i] = pieces[i][:cut] + pieces[i][cut + 1:]
        elif k == 4: pieces = pieces[:i + 1]
        else: pieces[i] = r.choice(['(', ')', '[', ']', ':', '.', ',', '=', '"', 'if ', 'else:', 'return ', 'for ', '\n', '\n    ', '-> int', ' is ', '0', '[]', 'é'])
        if len(pieces) < 2: break
    return ''.join(pieces)


def one(seed):
    own = os.path.join(folder, f't{seed}'); shutil.rmtree(own, ignore_errors=True); os.makedirs(own)
    source, exe = os.path.join(own, 'main.rit'), os.path.join(own, 'main.exe')
    for i, text in enumerate(damage(random.Random(seed)).split('\n--- ')):
        name, text = ('main.rit', text) if i == 0 else (text + '\n').split('\n', 1)
        if re.fullmatch(r'\w+\.rit', name): open(os.path.join(own, name), 'w', encoding='utf-8').write(text + '\n')
    try: p = subprocess.run([ritsu, 'build', '--agent', source, '-o', exe], capture_output=True, timeout=20)
    except subprocess.TimeoutExpired: return seed, 'hangs', None
    said = p.stderr.decode('utf-8', 'replace')
    wrong = None
    if p.returncode not in (0, 1): wrong = f'exit {p.returncode}: {said[:400]}'
    elif 'panicked' in said or 'machine code' in said or 'linking failed' in said: wrong = said[:400]
    elif p.returncode and not all(re.match(r'(\w+\.rit:)?\d+:\d+ \S|\.\.\. and ', line) for line in said.splitlines()): wrong = 'no place: ' + said[:300]
    elif p.returncode and not said.strip(): wrong = 'refused without a reason'
    if not wrong: shutil.rmtree(own)
    return seed, wrong, p.returncode


stop, built, refused, bad = time.time() + seconds, 0, 0, []
with ThreadPoolExecutor(4) as pool:
    while time.time() < stop and len(bad) < 6:
        for s, wrong, code in pool.map(one, range(seed, seed + 200)):
            if wrong: bad.append((s, wrong))
            elif code: refused += 1
            else: built += 1
        seed += 200
print(f'{refused} explained, {built} still built; next seed {seed}')
for s, wrong in bad[:8]: print(f'seed {s}: {wrong}')
sys.exit(bool(bad))
