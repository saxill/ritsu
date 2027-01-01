#!/usr/bin/env python3
"""Make the download of ritsu for the computer this runs on.

    python3 scripts/package.py          writes dist/ritsu-<computer>.tar.gz (.zip on Windows)

With --only-installed it makes do with the Rust targets this computer has, to
try the script out. Such a download builds for fewer computers: don't share it.
Share the ones GitHub makes (.github/workflows/downloads.yml): one made on your
own computer has the names of your folders inside.

The download holds ritsu, the linker it needs to make programs for Linux and
Windows, the examples and the licences. Whoever unpacks it needs no Rust.
"""
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""

LINUX = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl", "x86_64-pc-windows-gnu"]
MAC = ["x86_64-apple-darwin", "aarch64-apple-darwin"] + LINUX
# Rust's name for this computer: what the download is called, what it runs on,
# and the computers its ritsu must be able to build programs for.
DOWNLOADS = {
    "x86_64-apple-darwin": ("mac", "Intel Macs", MAC),
    "aarch64-apple-darwin": ("mac-arm", "Macs with Apple chips", MAC),
    "x86_64-unknown-linux-gnu": ("linux", "Linux on x86-64", LINUX),
    "aarch64-unknown-linux-gnu": ("linux-arm", "Linux on ARM", LINUX),
    "x86_64-pc-windows-msvc": ("windows", "Windows on x86-64", LINUX),
}


def run(*command, **more):
    return subprocess.run(command, check=True, cwd=ROOT, stdout=subprocess.PIPE, **more).stdout.decode()


def windows_imports(path):
    """The DLLs a Windows program asks for."""
    with open(path, "rb") as file:
        data = file.read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    count, optional_size = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    directories = optional + (112 if struct.unpack_from("<H", data, optional)[0] == 0x20B else 96)

    def at(address):
        for i in range(count):
            size, start, raw_size, raw = struct.unpack_from("<IIII", data, optional + optional_size + 40 * i + 8)
            if start <= address < start + max(size, raw_size):
                return raw + address - start
        sys.exit(f"{path} is not laid out as expected")

    table = struct.unpack_from("<I", data, directories + 8)[0]
    names, entry = [], at(table) if table else None
    while entry is not None and any(struct.unpack_from("<IIIII", data, entry)):
        name = at(struct.unpack_from("<I", data, entry + 12)[0])
        names.append(data[name : data.index(b"\0", name)].decode())
        entry += 20
    return names


def bring_libraries(program, sysroot, folder):
    """Copy what a program needs from Rust's own folders, and what that needs."""
    bin_folder, lib_folder = os.path.join(folder, "bin"), os.path.join(folder, "lib")
    waiting, seen = [program], set()
    while waiting:
        file = waiting.pop()
        if WINDOWS:
            wanted = [(name, os.path.join(sysroot, "bin", name), bin_folder) for name in windows_imports(file)]
            # Microsoft's C library is not part of every Windows.
            system = os.path.join(os.environ["SystemRoot"], "System32")
            wanted = [
                (name, os.path.join(system, name), to) if re.match(r"(?i)(vcruntime|msvcp)", name) and not os.path.exists(path) else (name, path, to)
                for name, path, to in wanted
            ]
        elif sys.platform == "darwin":
            listed = [line.split()[0] for line in run("otool", "-L", file).splitlines()[1:]]
            names = [os.path.basename(path) for path in listed if path.startswith(("@rpath/", "@loader_path/"))]
            wanted = [(name, os.path.join(sysroot, "lib", name), lib_folder) for name in names]
        else:
            names = re.findall(r"\(NEEDED\).*\[(.+)\]", run("readelf", "-d", file))
            wanted = [(name, os.path.join(sysroot, "lib", name), lib_folder) for name in names]
        for name, path, to in wanted:
            if name.lower() in seen or name == os.path.basename(file) or not os.path.isfile(path):
                continue
            seen.add(name.lower())
            os.makedirs(to, exist_ok=True)
            shutil.copy(path, os.path.join(to, name))
            waiting.append(os.path.join(to, name))


def crates(manifest, triple):
    """The libraries from other people that end up inside what is built."""
    found = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", manifest, "--filter-platform", triple))
    packages = {package["id"]: package for package in found["packages"]}
    nodes = {node["id"]: node for node in found["resolve"]["nodes"]}
    waiting, used = [found["resolve"]["root"]], set()
    while waiting:
        for dependency in nodes[waiting.pop()]["deps"]:
            if dependency["pkg"] not in used and any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                used.add(dependency["pkg"])
                waiting.append(dependency["pkg"])
    return [packages[i] for i in used]


def licences(folder, sysroot, triples):
    texts = os.path.join(folder, "licenses")
    documents = os.path.join(sysroot, "share", "doc", "rust")
    shutil.copytree(os.path.join(documents, "licenses"), os.path.join(texts, "rust", "licenses"))
    # The first has the notices for the standard library, the second for the linker and its LLVM.
    for notices in ["COPYRIGHT-library.html", "COPYRIGHT.html"]:
        shutil.copy(os.path.join(documents, notices), os.path.join(texts, "rust"))
    with open(os.path.join(documents, "licenses", "MIT.txt"), encoding="utf-8") as file:
        # Rust's copy is a blank form; musl's names go above it instead.
        mit = re.sub(r"(?m)^Copyright.*<year>.*\n+", "", file.read())
    with open(os.path.join(texts, "musl.txt"), "w", encoding="utf-8") as file:
        file.write("musl libc, https://musl.libc.org\nCopyright © 2005-2020 Rich Felker, et al.\nUnder the MIT licence:\n\n" + mit)

    used = {}
    for triple in triples:
        for manifest in ["Cargo.toml", os.path.join("runtime", "Cargo.toml")]:
            for package in crates(manifest, triple):
                used[f"{package['name']}-{package['version']}"] = package
    rows = []
    for name, package in sorted(used.items()):
        home = os.path.dirname(package["manifest_path"])
        files = [f for f in os.listdir(home) if f.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")) and os.path.isfile(os.path.join(home, f))]
        if files:
            os.makedirs(os.path.join(texts, "crates", name))
            for f in files:
                shutil.copy(os.path.join(home, f), os.path.join(texts, "crates", name, f))
            where = f"licenses/crates/{name}/"
        elif package["license"] == "Apache-2.0 WITH LLVM-exception":
            where = "licenses/rust/licenses/Apache-2.0.txt and LLVM-exception.txt"
        else:
            sys.exit(f"{name} ({package['license']}) came without the text of its licence")
        rows.append(f"| {package['name']} {package['version']} | {package['license']} | {where} |")

    extra = ""
    if sys.platform.startswith("linux"):
        # Rust builds zstd into its linker's LLVM on Linux.
        shutil.copy(os.path.join(ROOT, "scripts", "licences", "zstd.txt"), texts)
        rows.insert(0, "| zstd (in the linker) | BSD-3-Clause | licenses/zstd.txt |")
    if any(f.lower().startswith(("vcruntime", "msvcp")) for f in os.listdir(os.path.join(folder, "bin"))):
        extra += "| Microsoft Visual C++ runtime | Microsoft's redistribution terms | https://visualstudio.microsoft.com/license-terms/ |\n"
    with open(os.path.join(folder, "THIRD-PARTY.md"), "w", encoding="utf-8") as file:
        file.write(
            "# What else is in this download\n\n"
            "Ritsu itself is under the MIT licence (see LICENSE). It comes with other people's work,\n"
            "and programs built with it contain the Rust standard library, musl and the libraries below.\n\n"
            "| What | Licence | Text |\n|---|---|---|\n"
            "| rust-lld, the LLVM linker (and its LLVM library) | Apache-2.0 WITH LLVM-exception AND NCSA | licenses/rust/COPYRIGHT.html, licenses/rust/licenses/ |\n"
            "| libunwind | Apache-2.0 WITH LLVM-exception | licenses/rust/licenses/ |\n"
            "| Rust standard library | MIT OR Apache-2.0 | licenses/rust/ |\n"
            "| musl libc | MIT | licenses/musl.txt |\n" + extra + "\n".join(rows) + "\n"
        )


def read_me(name, system, version):
    here = ".\\bin\\ritsu.exe run examples\\hello.ri" if WINDOWS else "bin/ritsu run examples/hello.ri"
    lines = [f"Ritsu {version} for {system}", "https://github.com/saxill/ritsu", ""]
    if name.startswith("mac"):
        lines += [
            "Once, install Apple's command line tools, which ritsu uses to finish Mac programs:",
            "    xcode-select --install",
            "If your browser downloaded this and the Mac refuses to open it (it is not signed by Apple),",
            "run this, changing the path if you unpacked it somewhere else:",
            f"    xattr -dr com.apple.quarantine ~/Downloads/ritsu-{name}",
            "",
        ]
    if name.startswith("linux"):
        lines += ["This needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12).", ""]
    lines += ["Try it, from this folder:", f"    {here}", ""]
    lines += ["To type just \"ritsu\" anywhere, add the bin folder here to your PATH."]
    lines += ["Keep the folders here together: ritsu uses the linker beside it."]
    return "\n".join(lines) + "\n"


def main():
    host = re.search(r"^host: (\S+)", run("rustc", "-vV"), re.M)[1]
    if host not in DOWNLOADS:
        sys.exit(f"there is no download for {host}")
    name, system, triples = DOWNLOADS[host]
    sysroot = run("rustc", "--print", "sysroot").strip()
    missing = [t for t in triples if not os.path.isdir(os.path.join(sysroot, "lib", "rustlib", t, "lib"))]
    if missing and "--only-installed" in sys.argv:
        print("only for trying out: this download can't build for " + " ".join(missing))
        triples = [t for t in triples if t not in missing]
    elif missing:
        sys.exit("this download must build for more computers; first run: rustup target add " + " ".join(missing))

    environment = dict(os.environ)
    if WINDOWS:
        # So that ritsu needs nothing installed to start.
        environment["RUSTFLAGS"] = "-C target-feature=+crt-static"
    subprocess.run(["cargo", "build", "--release", "--locked"], check=True, cwd=ROOT, env=environment)

    dist = os.path.join(ROOT, "dist")
    folder = os.path.join(dist, f"ritsu-{name}")
    shutil.rmtree(folder, ignore_errors=True)
    os.makedirs(os.path.join(folder, "bin"))
    ritsu = os.path.join(ROOT, "target", "release", "ritsu" + EXE)
    if WINDOWS and any(re.match(r"(?i)vcruntime|msvcp", dll) for dll in windows_imports(ritsu)):
        sys.exit("ritsu.exe would need Microsoft's C library installed")
    shutil.copy(ritsu, os.path.join(folder, "bin"))
    linker = os.path.join(folder, "bin", "rust-lld" + EXE)
    shutil.copy(os.path.join(sysroot, "lib", "rustlib", host, "bin", "rust-lld" + EXE), linker)
    bring_libraries(linker, sysroot, folder)
    # Only the examples that are part of the project, not files left lying beside them.
    for example in run("git", "ls-files", "examples").split():
        to = os.path.join(folder, example)
        os.makedirs(os.path.dirname(to), exist_ok=True)
        shutil.copy(os.path.join(ROOT, example), to)
    shutil.copy(os.path.join(ROOT, "LICENSE"), folder)
    version = re.search(r'^version = "(.+)"', open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8").read(), re.M)[1]
    with open(os.path.join(folder, "README.txt"), "w", encoding="utf-8", newline="\r\n" if WINDOWS else "\n") as file:
        file.write(read_me(name, system, version))
    licences(folder, sysroot, triples)

    files = sorted(os.path.join(top, f) for top, _, inside in os.walk(folder) for f in inside)
    if WINDOWS:
        archive = folder + ".zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as out:
            for file in files:
                out.write(file, os.path.relpath(file, dist))
    else:
        archive = folder + ".tar.gz"

        def nobody(entry):
            # The names of the person or machine that packed it stay out.
            entry.uid = entry.gid = 0
            entry.uname = entry.gname = ""
            return entry

        with tarfile.open(archive, "w:gz") as out:
            for file in files:
                out.add(file, os.path.relpath(file, dist), filter=nobody)
    shutil.rmtree(folder)
    print(f"{os.path.relpath(archive, ROOT)}: {os.path.getsize(archive) / 1e6:.0f} MB")


if __name__ == "__main__":
    main()
