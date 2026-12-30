"""How fast the finished programs run: Ritsu against Rust, Go and Python.

usage: speed.py <ritsu> <folder> [--rounds N] [names...]

Each program does the same work in every language and must print the same
thing. "rust" is what `cargo build --release` makes. "rust+checks" also stops on
number overflow, as Ritsu always does.
"""
import argparse, os, statistics, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
NAMES = ["primes", "collatz", "records", "words", "json", "threads"]
RUST = ["rustc", "--edition", "2024", "-A", "warnings", "-C", "opt-level=3"]
CARGO = '''[package]
name = "out"
version = "0.0.0"
edition = "2024"
[dependencies]
serde = { version = "1", features = ["derive"] }
# Without "float_roundtrip", serde reads some decimals back slightly wrong.
serde_json = { version = "1", features = ["float_roundtrip"] }
[workspace]
'''


def done(command, **options):
    made = subprocess.run(command, capture_output=True, text=True, **options)
    if made.returncode:
        sys.exit(f"{command}\n{made.stderr[:3000]}")
    return made.stdout


def build(name, folder, ritsu):
    """The command that runs each language's program."""
    folder.mkdir(parents=True, exist_ok=True)
    source = lambda end: str(HERE / f"{name}.{end}")
    env = dict(os.environ, GOCACHE=str(folder.parent / "gocache"), GOTOOLCHAIN="local", GOPROXY="off", GOFLAGS="")
    runs = {}
    done([ritsu, "build", source("ri"), "-o", str(folder / "ritsu")])
    runs["ritsu"] = [str(folder / "ritsu")]
    done(["go", "build", "-o", str(folder / "go"), source("go")], env=env)
    runs["go"] = [str(folder / "go")]
    for label, checks in [("rust", "off"), ("rust+checks", "on")]:
        out = folder / label
        if "serde" in Path(source("rs")).read_text():
            package = folder / f"cargo-{checks}"
            (package / "src").mkdir(parents=True, exist_ok=True)
            (package / "Cargo.toml").write_text(CARGO)
            (package / "src/main.rs").write_text(Path(source("rs")).read_text())
            flags = dict(env, CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=str(checks == "on").lower(), CARGO_NET_OFFLINE="true")
            done(["cargo", "build", "--release", "--offline"], cwd=package, env=flags)
            out.write_bytes((package / "target/release/out").read_bytes())
            out.chmod(0o755)
        else:
            done(RUST + ["-C", f"overflow-checks={checks}", "-o", str(out), source("rs")])
        runs[label] = [str(out)]
    if (HERE / f"{name}.py").exists():
        runs["python"] = [sys.executable, "-I", source("py")]
    return runs


def main():
    args = argparse.ArgumentParser()
    args.add_argument("ritsu")
    args.add_argument("folder")
    args.add_argument("names", nargs="*", default=NAMES)
    args.add_argument("--rounds", type=int, default=5)
    args = args.parse_args()
    ritsu, folder = str(Path(args.ritsu).resolve()), Path(args.folder).resolve()
    for name in args.names:
        runs = build(name, folder / name, ritsu)
        times = {label: [] for label in runs}
        said = {}
        labels = list(runs)
        for round_ in range(args.rounds + 1):
            # A different order each round, so none always goes after the same one.
            for label in labels[round_ % len(labels):] + labels[:round_ % len(labels)]:
                if label == "python" and round_ > 3:
                    continue
                start = time.perf_counter()
                said[label] = done(runs[label]).strip().lower()
                if round_:  # the first run of a new program is slower on a Mac
                    times[label].append(time.perf_counter() - start)
        if len(set(said.values())) != 1:
            sys.exit(f"{name}: the programs disagree: {said}")
        base = statistics.median(times["ritsu"])
        print(f"{name}: all print {said['ritsu']!r}")
        for label in labels:
            mid = statistics.median(times[label])
            print(f"  {label:12} {mid:8.3f}s  (from {min(times[label]):.3f} to {max(times[label]):.3f})  {mid / base:6.2f}x ritsu", flush=True)


main()
