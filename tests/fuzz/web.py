"""Send a Ritsu site requests that are broken, cut off, mixed up or hostile.

    python3 web.py <ritsu> <folder> <seconds> <seed>

After each of them the site has to give a proper answer or hang up, keep all
its memory in order, and still answer the next visitor.
"""

import errno
import json
import os
import random
import re
import socket
import subprocess
import sys
import threading
import time

RITSU, FOLDER, SECONDS, SEED = os.path.abspath(sys.argv[1]), sys.argv[2], float(sys.argv[3]), int(sys.argv[4])

SITE = r'''
group Item(name is str, count is int, tags is list[str] = [], more is dict[str, float] = {})

page "/":
    return h"<p>hello</p>"

page "/add/{a is int}/{b is int}" -> int:
    return a * 2 + b

page "/say/{what}"(times is int = 1, loud is bool = False, marks is list[int] = []) -> str:
    if times > 50:
        http.stop(400, "too many")
    if len(marks) > 2:
        print(marks)
        return what[marks[0]]
    return what * times

page "/half/{x is float}":
    return h"<a href=\"{(x -> str)}\" title=\"{x}\">{x / 2}</a>"

post "/item"(item is Item) -> Item:
    item.tags.add(item.name)
    return item

post "/form"(name is str, age is int, ok is bool, xs is list[str]) -> html:
    http.set_cookie("name", name[:20], 1)
    return h"<p title=\"{name}\">{name} {age} {ok} {[h"<b>{x}</b>" for x in xs]}</p>"

put "/raw":
    http.set_status(201)
    return http.body() + http.header("x-one") + http.cookie("c")

page "/files/{path...}":
    http.file("files", path)

delete "/note/{name}":
    try:
        file.write("files/note.txt", name)
        if name == "stop":
            http.stop(409, h"<p>{name}</p>")
        fail("no")
    except why:
        return why

serve on 0
'''

os.makedirs(os.path.join(FOLDER, "files", "sub"), exist_ok=True)
with open(os.path.join(FOLDER, "site.ri"), "w") as f:
    f.write(SITE)
with open(os.path.join(FOLDER, "files", "a.txt"), "w") as f:
    f.write("0123456789")
with open(os.path.join(FOLDER, "secret.txt"), "w") as f:
    f.write("SECRET")

errors = open(os.path.join(FOLDER, "stderr.txt"), "wb")
subprocess.run([RITSU, "build", "site.ri", "-o", "site.exe"], cwd=FOLDER, check=True)
site = subprocess.Popen([os.path.abspath(os.path.join(FOLDER, "site.exe"))], cwd=FOLDER, stdout=subprocess.PIPE, stderr=errors, env=dict(os.environ, RITSU_MEMORY="1"))
first = site.stdout.readline().decode()
assert first.startswith("http://localhost:"), (first, open(errors.name).read())
PORT = int(first.strip().rsplit(":", 1)[1])
threading.Thread(target=lambda: [None for _ in site.stdout], daemon=True).start()

PATHS = ["/", "/add/3/4", "/say/hey", "/say/hey?times=3", "/say/hey?marks=1&marks=2&marks=0", "/say/hey?marks=9&marks=2&marks=0", "/say/h%C3%A9", "/half/2.5",
         "/item", "/form", "/raw", "/files/a.txt", "/files/../secret.txt", "/files/%2e%2e/secret.txt", "/files/..%2fsecret.txt", "/files//secret.txt",
         "/files/sub", "/note/stop", "/note/x", "/add/99999999999999999999/1", "/add/-9223372036854775808/1", "/say/", "/half/1e999", "/half/nan", "*", "//", "/%", "/%zz", "/%ff", "/%00"]
METHODS = ["GET", "GET", "GET", "HEAD", "POST", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "BREW", "get", ""]
JUNK = [b"\r\n", b"\n", b"\r", b"\0", b" ", b":", b"%", b"/", b"..", b"\xff\xfe", b"{", b"}", b"\"", b"&", b"=", b"HTTP/1.1", b"Host: x\r\n", b"9" * 30, b"-1", b"a" * 5000, "é😀".encode(), b"<script>"]


def value(r):
    return r.choice([None, True, False, 0, -1, 3, 1.5, 1e300, 10 ** 20, "", "a", "<b>&\"'", "é😀\u0000", [], ["a"], [1], {}, {"a": 1}, {"name": "x"}])


def body(r):
    kind = r.randrange(5)
    if kind == 0:
        item = {"name": "a<b", "count": 3, "tags": ["x"], "more": {"a": 1.5}}
        for name in list(item):
            if r.random() < 0.3:
                item[name] = value(r)
            if r.random() < 0.1:
                del item[name]
        whole = {"item": item} if r.random() < 0.9 else item
        return "application/json", json.dumps(whole).encode()
    if kind == 1:
        parts = [r.choice(["name", "age", "ok", "xs", "xs", "other", ""]) + r.choice(["=", "", "=="]) + r.choice(["", "a+b", "3", "on", "%41", "%", "%ff", "maybe", "1e5"]) for _ in range(r.randrange(7))]
        return "application/x-www-form-urlencoded", "&".join(parts).encode()
    if kind == 2:
        out = b""
        for name in r.sample(["name", "age", "ok", "xs", "xs"], r.randrange(6)):
            out += b"--XX\r\nContent-Disposition: form-data; name=\"" + name.encode() + b"\"\r\n\r\n" + r.choice([b"3", b"", b"a\r\nb", b"\xff", b"--XX"]) + b"\r\n"
        return "multipart/form-data; boundary=" + r.choice(["XX", "\"XX\"", "XX", "", "YY"]), out + b"--XX--\r\n"
    if kind == 3:
        return r.choice(["text/plain", "", "image/png"]), r.randbytes(r.randrange(200))
    return "application/json", r.choice([b"[1]", b"{", b"{}", b"\"a\"", b"{\"item\": " + b"[" * 5000, b"\xff"])


def request(r):
    path = r.choice(PATHS)
    head = f"{r.choice(METHODS)} {path} HTTP/{r.choice(['1.1'] * 9 + ['1.0', '2', '9.9', 'x'])}\r\n".encode()
    lines = [b"Host: localhost:" + str(PORT).encode()]
    data = b""
    if r.random() < 0.6:
        kind, data = body(r)
        lines.append(b"Content-Type: " + kind.encode())
        how = r.random()
        if how < 0.7:
            lines.append(b"Content-Length: " + str(len(data)).encode())
        elif how < 0.9:
            lines.append(b"Transfer-Encoding: chunked")
            chunks = b""
            while data:
                size = r.randrange(1, 60)
                chunks += f"{len(data[:size]):x}\r\n".encode() + data[:size] + b"\r\n"
                data = data[size:]
            data = chunks + b"0\r\n\r\n"
        else:
            lines.append(b"Content-Length: " + r.choice([b"-1", b"5, 5", b"0x5", b"99999999999", b"99999999999999999999999", b"+3", b" 3 3"]))
    for extra in [b"Accept: text/html", b"Connection: close", b"Connection: keep-alive", b"Range: bytes=" + r.choice([b"0-1", b"5-", b"-3", b"20-", b"3-1", b"a-b", b"-0", b"99999999999999999999-"]),
                  b"Cookie: " + r.choice([b"c=1", b"c", b"=;;c=%41", b"c=\"x\""]), b"X-One: " + r.choice([b"1", b"\xc3\xa9", b""]), b"Expect: 100-continue", b"Origin: http://evil.example",
                  b"Sec-Fetch-Site: " + r.choice([b"cross-site", b"same-origin", b"none"]), b"If-None-Match: " + r.choice([b"*", b"\"a\"", b"W/"]), b"Host: localhost"]:
        if r.random() < 0.12:
            lines.append(extra)
    r.shuffle(lines)
    whole = head + b"".join(line + b"\r\n" for line in lines) + b"\r\n" + data
    for _ in range(r.choice([0, 0, 0, 1, 1, 3])):
        at = r.randrange(len(whole) + 1)
        how = r.randrange(4)
        if how == 0:
            whole = whole[:at] + r.choice(JUNK) + whole[at:]
        elif how == 1:
            whole = whole[:at] + whole[at + r.randrange(1, 20):]
        elif how == 2:
            whole = whole[:at] + bytes([r.randrange(256)]) + whole[at + 1:]
        else:
            whole = whole[:at]
    return whole


def answers(data):
    """Take answers apart. Fails if one is not well made."""
    count = 0
    while data:
        head, end, rest = data.partition(b"\r\n\r\n")
        assert end, ("no end of the head", data[:300])
        lines = head.split(b"\r\n")
        found = re.fullmatch(rb"HTTP/1\.1 (\d{3}) [ -~]+", lines[0])
        assert found, ("no proper first line", lines[0][:300])
        status = int(found[1])
        headers = []
        for line in lines[1:]:
            assert re.fullmatch(rb"[A-Za-z-]+: [^\r\n\0]*", line), ("no proper header", line[:300])
            headers.append(line.split(b": ", 1))
        lengths = [v for k, v in headers if k == b"Content-Length"]
        if status == 100:
            data = rest
            continue
        assert status != 500 or b"wrong here" in rest or not rest or rest[:8] == b"HTTP/1.1", ("a failure without words", data[:300])
        assert b"SECRET" not in rest, ("a secret", data[:300])
        assert len(lengths) == (0 if status in (204, 304) else 1), ("no clear length", head)
        count += 1
        length = int(lengths[0]) if lengths else 0
        # An answer to HEAD has a length and nothing after it.
        data = b"" if len(rest) < length or rest[:8] == b"HTTP/1.1" else rest[length:]
        if len(rest) < length:
            assert not rest, ("cut off", head, rest[:300])
    return count


problems = []
total = [0, 0]


def visit(number):
    r = random.Random(SEED * 1000 + number)
    until = time.time() + SECONDS
    while time.time() < until and not problems:
        sent = b"".join(request(r) for _ in range(r.choice([1, 1, 1, 2, 3])))
        try:
            with socket.create_connection(("127.0.0.1", PORT), 20) as s:
                s.settimeout(20)
                got = b""
                try:
                    if r.random() < 0.1:
                        for i in range(0, len(sent), 97):
                            s.sendall(sent[i:i + 97])
                    else:
                        s.sendall(sent)
                    if r.random() < 0.05:
                        continue  # Hang up without looking at the answer.
                    s.shutdown(socket.SHUT_WR)
                    while piece := s.recv(65536):
                        got += piece
                except (ConnectionResetError, BrokenPipeError):
                    got = b""
                total[1] += answers(got)
            total[0] += 1
            if r.random() < 0.1:
                with socket.create_connection(("127.0.0.1", PORT), 20) as s:
                    s.settimeout(20)
                    s.sendall(b"GET /add/20/2 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    got = b""
                    while piece := s.recv(65536):
                        got += piece
                    assert got.startswith(b"HTTP/1.1 200 ") and got.endswith(b"\r\n\r\n42"), ("a plain visitor", got)
        except Exception as e:
            if isinstance(e, OSError) and e.errno in (errno.EADDRNOTAVAIL, 10048):
                time.sleep(1)  # This computer has used up its ports for now.
                continue
            problems.append((repr(e), sent))


visitors = [threading.Thread(target=visit, args=(i,)) for i in range(8)]
[v.start() for v in visitors]
[v.join() for v in visitors]
if site.poll() is not None:
    problems.insert(0, (f"the site ended with {site.returncode}", b""))
site.kill()
site.wait()
said = open(errors.name, errors="replace").read()
# Only "Something went wrong here" pages explain themselves.
odd = [line for line in said.splitlines() if "memory:" in line or "panicked" in line or "stack" in line]
if odd:
    problems.append((odd[0], b""))
for what, sent in problems[:3]:
    print(what)
    print(sent[:3000])
print(f"{total[0]} visits, {total[1]} answers, {len(problems)} problems")
sys.exit(1 if problems else 0)
