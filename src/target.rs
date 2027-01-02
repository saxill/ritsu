//! The kinds of computer a program can be built for, and how to link for each.

use std::path::{Path, PathBuf};
use std::process::Command;

include!(concat!(env!("OUT_DIR"), "/parts.rs"));

/// The name used after "--for", and Rust's name for the same thing.
const TARGETS: &[(&str, &str)] = &[
    ("mac", "x86_64-apple-darwin"),
    ("mac-arm", "aarch64-apple-darwin"),
    ("linux", "x86_64-unknown-linux-musl"),
    ("linux-arm", "aarch64-unknown-linux-musl"),
    ("windows", "x86_64-pc-windows-gnu"),
];

pub struct Target {
    pub triple: &'static str,
    parts: &'static [(&'static str, &'static [u8])],
}

impl Target {
    pub fn named(name: &str) -> Result<Target, String> {
        let Some((_, triple)) = TARGETS.iter().find(|(n, _)| *n == name) else {
            return Err(format!("ritsu can't build for \"{name}\"; choose mac, mac-arm, linux, linux-arm or windows"));
        };
        let Some((triple, parts)) = PARTS.iter().find(|(t, _)| t == triple) else {
            return Err(format!(
                "this copy of ritsu was made without support for {name}. To add it, run \"rustup target add {triple}\" and build ritsu again"
            ));
        };
        if triple.contains("apple") && !cfg!(target_os = "macos") {
            return Err("programs for a Mac can only be built on a Mac".into());
        }
        Ok(Target { triple, parts })
    }

    /// The computer this is running on.
    pub fn here() -> Result<Target, String> {
        let arm = cfg!(target_arch = "aarch64");
        Target::named(match std::env::consts::OS {
            "macos" if arm => "mac-arm",
            "macos" => "mac",
            "windows" => "windows",
            _ if arm => "linux-arm",
            _ => "linux",
        })
    }

    pub fn is_windows(&self) -> bool {
        self.triple.contains("windows")
    }

    /// Join the program's machine code with the runtime. Everything goes
    /// through `folder`, which is thrown away afterwards.
    pub fn link(&self, folder: &Path, object: &[u8], out: &Path) -> Result<(), String> {
        let write = |name: &str, bytes: &[u8]| {
            let path = folder.join(name);
            std::fs::write(&path, bytes).map_err(|e| format!("could not write {}: {e}", path.display()))
        };
        write("program.o", object)?;
        for (name, bytes) in self.parts {
            write(name, bytes)?;
        }
        let at = |name: &str| folder.join(name);
        // What a program does not use of it is left out again.
        // Windows keeps all that is linked, so a program that never calls it
        // gets empty stand-ins.
        let wanted = if self.is_windows() && !calls_sqlite(object) { "no_sqlite3.o" } else { "sqlite3.o" };
        let database = self.parts.iter().any(|(name, _)| *name == wanted).then(|| at(wanted));
        if database.is_none() && calls_sqlite(object) {
            return Err(format!("this copy of ritsu has no SQLite for {}; install Zig and build ritsu again", self.triple));
        }
        let mut command = if self.triple.contains("apple") { self.mac_linker() } else { lld()? };
        if self.triple.contains("apple") {
            command.arg(at("program.o")).arg(at("libritsu_rt.a"));
            // "-S" leaves out where the linker found things, so the same program gives the same file.
            command.args(&database);
            command.args(["-Wl,-dead_strip", "-Wl,-S", "-Wl,-stack_size,0x4000000"]);
        } else if self.is_windows() {
            command.args(["-flavor", "gnu", "-m", "i386pep", "--gc-sections", "-s", "--subsystem", "console"]);
            command.args(["--entry", "rt_windows_start", "--stack", "67108864"]);
            // Windows programs otherwise carry the time they were linked, so no two are alike.
            command.arg("--no-insert-timestamp");
            command.arg(at("program.o")).args(&database).arg(at("libritsu_rt.a"));
            // What it uses of Windows itself.
            command.args(self.parts.iter().filter(|(name, _)| name.ends_with(".lib")).map(|(name, _)| at(name)));
        } else {
            // One file with everything in it, so it runs on any Linux.
            command.args(["-flavor", "gnu", "-static", "--gc-sections", "-s"]);
            command.args(["crt1.o", "crti.o", "program.o"].map(at)).args(&database);
            command.arg("--start-group").args(["libritsu_rt.a", "libunwind.a", "libc.a"].map(at)).arg("--end-group");
            command.arg(at("crtn.o"));
        }
        let linked = command.arg("-o").arg(out).output().map_err(|e| format!("could not run the linker: {e}"))?;
        if !linked.status.success() {
            return Err(format!("linking failed:\n{}", String::from_utf8_lossy(&linked.stderr)));
        }
        Ok(())
    }

    /// Apple's "cc" is a launcher that looks up the real compiler on every call,
    /// which can cost most of a second. Go to the real one when it is where
    /// Xcode or the command line tools put it, and fall back to "cc".
    fn mac_linker(&self) -> Command {
        let chosen = std::env::var_os("DEVELOPER_DIR")
            .map(PathBuf::from)
            .or_else(|| std::fs::read_link("/var/db/xcode_select_link").ok());
        let layouts = [
            ("Toolchains/XcodeDefault.xctoolchain/usr/bin/clang", "Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"),
            ("usr/bin/clang", "SDKs/MacOSX.sdk"),
        ];
        let places = chosen.into_iter().chain([PathBuf::from("/Library/Developer/CommandLineTools")]);
        let found = places
            .flat_map(|place| layouts.map(|(clang, sdk)| (place.join(clang), place.join(sdk))))
            .find(|(clang, sdk)| clang.is_file() && sdk.is_dir());
        let mut command = match found {
            Some((clang, sdk)) => {
                let mut command = Command::new(clang);
                command.arg("-isysroot").arg(sdk);
                command
            }
            None => Command::new("cc"),
        };
        // The oldest macOS each kind of Mac can run the program on.
        if self.triple.starts_with("aarch64") {
            command.args(["-arch", "arm64", "-mmacosx-version-min=11.0"]);
        } else {
            command.args(["-arch", "x86_64", "-mmacosx-version-min=10.13"]);
        }
        command
    }
}

/// Rust's own linker, which can link for Linux and Windows from anywhere. A
/// downloaded copy of ritsu brings it along; one built here uses Rust's.
fn lld() -> Result<Command, String> {
    let name = format!("rust-lld{}", std::env::consts::EXE_SUFFIX);
    if let Some(linker) = beside_ritsu(&name) {
        // It finds its own libraries, in "lib" next to the folder it is in.
        return Ok(Command::new(linker));
    }
    let sysroot = Path::new(env!("RITSU_SYSROOT"));
    let linker = sysroot.join("lib/rustlib").join(env!("RITSU_HOST")).join("bin").join(&name);
    if !linker.is_file() {
        return Err("could not find the linker \"rust-lld\". In a downloaded copy of ritsu it belongs in the same folder as ritsu; otherwise it comes with Rust, from https://rustup.rs".into());
    }
    let mut command = Command::new(linker);
    for variable in ["DYLD_LIBRARY_PATH", "LD_LIBRARY_PATH"] {
        command.env(variable, sysroot.join("lib"));
    }
    if cfg!(windows) {
        let mut path = sysroot.join("bin").into_os_string();
        path.push(";");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        command.env("PATH", path);
    }
    Ok(command)
}

/// A file in the folder ritsu is in, also when ritsu was reached through a shortcut.
fn beside_ritsu(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let real = std::fs::canonicalize(&exe).ok();
    [Some(exe), real].into_iter().flatten().filter_map(|exe| Some(exe.parent()?.join(name))).find(|p| p.is_file())
}

/// Whether the program's machine code calls any of the "sqlite" functions.
fn calls_sqlite(bytes: &[u8]) -> bool {
    use cranelift_object::object::{Object, ObjectSection, ObjectSymbol, RelocationTarget, SymbolIndex};
    let Ok(object) = cranelift_object::object::File::parse(bytes) else { return true };
    let name = |at: SymbolIndex| object.symbol_by_index(at).ok().and_then(|symbol| symbol.name().ok().map(str::to_string));
    object.sections().flat_map(|section| section.relocations()).any(|(_, relocation)| match relocation.target() {
        RelocationTarget::Symbol(at) => name(at).is_some_and(|name| name.starts_with("rt_sqlite_")),
        _ => false,
    })
}
