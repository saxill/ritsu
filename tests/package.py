#!/usr/bin/env python3
"""Unpack a download and use it the way someone without Rust would.

    python3 tests/package.py dist/ritsu-linux.tar.gz

It builds for linux, linux-arm and windows, unless you name fewer after the file.
Run it where Rust can't be reached, or it proves nothing and says so.
"""
import os
import shutil
import subprocess
import sys
import tempfile


def fail(why):
    sys.exit("FAILED: " + why)


def rust_is_reachable():
    try:
        return subprocess.run(["rustc", "--version"], capture_output=True).returncode == 0
    except OSError:
        return False


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    if rust_is_reachable():
        fail(f"Rust can still be reached here ({shutil.which('rustc')}); hide it first")
    windows = os.name == "nt"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
        work = os.path.realpath(work)
        shutil.unpack_archive(os.path.abspath(sys.argv[1]), work)
        inside = os.listdir(work)
        if len(inside) != 1:
            fail(f"the download should unpack to one folder, not {inside}")
        root = os.path.join(work, inside[0])
        ritsu = os.path.join(root, "bin", "ritsu.exe" if windows else "ritsu")
        for name in ["LICENSE", "README.txt", "THIRD-PARTY.md", "licenses", "examples"]:
            if not os.path.exists(os.path.join(root, name)):
                fail(f"the download has no {name}")

        def text(*path):
            if not os.path.isfile(os.path.join(root, *path)):
                fail("the download has no " + "/".join(path))
            with open(os.path.join(root, *path), encoding="utf-8", errors="replace") as file:
                return file.read()

        text("licenses", "rust", "COPYRIGHT.html")  # The linker's notices are in it.
        if "<year>" in text("licenses", "musl.txt"):
            fail("musl's licence still has the blanks of a template")
        # Run from the home folder, a command ending in "." would reach every file there.
        if any(line.strip().startswith("xattr") and line.strip().endswith(" .") for line in text("README.txt").splitlines()):
            fail("README.txt has a command that depends on which folder it is run in")

        environment = dict(os.environ, RITSU_CACHE=os.path.join(work, "cache"))
        for name in ["LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"]:
            environment.pop(name, None)

        def use(program, *arguments):
            done = subprocess.run([program, *arguments], cwd=root, env=environment, capture_output=True)
            if done.returncode != 0:
                said = (done.stdout + done.stderr).decode(errors="replace")
                fail(f"ritsu {' '.join(arguments)}\n{said}")
            return done.stdout

        # On this computer.
        for example in ["hello", "primes"]:
            if not use(ritsu, "run", os.path.join("examples", example + ".ri")).strip():
                fail(f"{example} printed nothing")

        # For other computers, which needs the linker that came in the download.
        def build(program, target, start):
            out = os.path.join(work, "built-" + target)
            use(program, "build", os.path.join("examples", "hello.ri"), "--for", target, "-o", out)
            with open(out, "rb") as made:
                if made.read(len(start)) != start:
                    fail(f"the {target} program is not one")
            os.remove(out)

        for target in sys.argv[2:] or ["linux", "linux-arm", "windows"]:
            build(ritsu, target, b"MZ" if target == "windows" else b"\x7fELF")

        # Through a shortcut, as when "ritsu" is put somewhere on the PATH.
        if not windows:
            shortcut = os.path.join(work, "shortcut")
            os.symlink(ritsu, shortcut)
            build(shortcut, "linux", b"\x7fELF")

    print(f"{os.path.basename(sys.argv[1])}: unpacked and used without Rust")


if __name__ == "__main__":
    main()
