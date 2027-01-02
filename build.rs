//! Compile the runtime library once for each kind of computer whose Rust parts
//! are installed, so the compiler can carry them inside itself.
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::{env, fs};

const TRIPLES: &[&str] = &[
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
    "x86_64-pc-windows-gnu",
];

/// The parts of Windows a program uses. Written out here because Rust does not
/// bring its own copy, and asking for a separate toolchain would be a burden.
const WINDOWS: &[(&str, &[&str])] = &[
    (
        "kernel32",
        &[
            "AddVectoredExceptionHandler", "CloseHandle", "CreateFileMappingA", "CreateFileW", "CreateToolhelp32Snapshot",
            "DuplicateHandle", "ExitProcess", "FlsAlloc", "FlsFree", "FlsSetValue", "FormatMessageW", "GetConsoleMode",
            "GetConsoleOutputCP", "GetCurrentDirectoryW", "GetCurrentProcess", "GetCurrentProcessId", "GetCurrentThread",
            "GetCurrentThreadId", "GetEnvironmentVariableW", "GetFileInformationByHandle", "GetFileInformationByHandleEx",
            "GetFullPathNameW", "GetLastError", "GetModuleFileNameW", "GetModuleHandleA", "GetModuleHandleExW",
            "GetModuleHandleW", "GetProcAddress", "GetProcessHeap", "GetStdHandle", "HeapAlloc", "HeapFree", "HeapReAlloc",
            "InitOnceBeginInitialize", "InitOnceComplete", "IsThreadAFiber", "LoadLibraryA", "LoadLibraryExA", "MapViewOfFile",
            "Module32FirstW", "Module32NextW", "MultiByteToWideChar", "QueryPerformanceCounter", "SetLastError",
            "SetThreadStackGuarantee", "Sleep", "TlsAlloc", "TlsFree", "TlsGetValue", "TlsSetValue", "UnmapViewOfFile",
            "WaitForSingleObject", "WaitForSingleObjectEx", "WideCharToMultiByte", "WriteConsoleW", "WriteFile",
            "WriteFileEx", "SleepEx", "CreateWaitableTimerExW", "SetWaitableTimer", "CreateMutexA", "ReleaseMutex", "lstrlenW",
            // Files, folders, time and threads.
            "AcquireSRWLockExclusive", "AcquireSRWLockShared", "CancelIo", "CopyFileExW", "CreateDirectoryW",
            "CreateEventW", "CreateHardLinkW", "CreateSymbolicLinkW", "CreateThread", "DeleteFileW", "DeviceIoControl",
            "FindClose", "FindFirstFileExW", "FindNextFileW", "FlushFileBuffers", "FreeEnvironmentStringsW",
            "GetCommandLineW", "GetEnvironmentStringsW", "GetFileAttributesW", "GetFileSizeEx", "GetFileType",
            "GetExitCodeProcess", "GetProcessId", "TerminateProcess", "GetFinalPathNameByHandleW", "GetSystemDirectoryW", "GetWindowsDirectoryW",
            "WaitForMultipleObjects", "CreateProcessW", "CompareStringOrdinal", "GetOverlappedResult", "GetSystemInfo", "GetSystemTimeAsFileTime",
            "GetSystemTimePreciseAsFileTime", "GetTempPathW", "LockFileEx", "MoveFileExW", "QueryPerformanceFrequency",
            "ReadConsoleW", "ReadFile", "ReadFileEx", "ReleaseSRWLockExclusive", "ReleaseSRWLockShared", "RemoveDirectoryW",
            "SetCurrentDirectoryW", "SetEnvironmentVariableW", "SetFileAttributesW", "SetFileInformationByHandle",
            "SetFilePointerEx", "SetFileTime", "SetHandleInformation", "SwitchToThread", "TryAcquireSRWLockExclusive",
            "TryAcquireSRWLockShared", "UnlockFile", "GetLogicalDrives", "QueryDosDeviceW",
            // What SQLite asks for besides.
            "AreFileApisANSI", "CreateFileA", "CreateFileMappingW", "DeleteCriticalSection", "DeleteFileA",
            "EnterCriticalSection", "FlushViewOfFile", "FormatMessageA", "GetDiskFreeSpaceA", "GetDiskFreeSpaceW",
            "GetFileAttributesA", "GetFileAttributesExW", "GetFileSize", "GetFullPathNameA", "GetSystemTime",
            "GetTempPathA", "GetTickCount", "GetVersionExA", "GetVersionExW", "HeapCompact", "HeapCreate",
            "HeapDestroy", "HeapSize", "HeapValidate", "InitializeCriticalSection", "InitializeSRWLock", "LoadLibraryW",
            "LocalFree", "LockFile", "OutputDebugStringA", "OutputDebugStringW", "SetEndOfFile", "SetFilePointer",
            "SystemTimeToFileTime", "TryEnterCriticalSection", "UnlockFileEx",
            "GetDriveTypeW", "GetTickCount64", "LeaveCriticalSection",
        ],
    ),
    (
        "ntdll",
        &[
            "NtCreateFile", "NtCreateNamedPipeFile", "NtOpenFile", "NtQueryVolumeInformationFile", "NtReadFile", "NtWriteFile", "RtlCaptureContext", "RtlLookupFunctionEntry", "RtlNtStatusToDosError",
            "RtlVirtualUnwind", "__C_specific_handler",
        ],
    ),
    ("api-ms-win-core-synch-l1-2-0", &["WaitOnAddress", "WakeByAddressAll", "WakeByAddressSingle"]),
    (
        "ws2_32",
        &[
            "FreeAddrInfoW", "GetAddrInfoW", "GetHostNameW", "WSACleanup", "WSADuplicateSocketW", "WSAGetLastError", "WSAIoctl",
            "WSAPoll", "WSARecv", "WSASend", "WSASocketW", "WSAStartup", "accept", "bind", "closesocket", "connect",
            "freeaddrinfo", "getaddrinfo", "getpeername", "getsockname", "getsockopt", "ioctlsocket", "listen", "recv",
            "recvfrom", "select", "send", "sendto", "setsockopt", "shutdown",
        ],
    ),
    ("bcrypt", &["BCryptGenRandom"]),
    ("advapi32", &["SystemFunction036"]),
    ("msvcrt", &["acos", "asin", "atan", "atan2", "cos", "exp", "floor", "fmod", "log", "log10", "pow", "sin", "sqrt", "tan", "memcmp", "memcpy", "memmove", "memset", "strlen", "wcslen",
        "_beginthreadex", "_endthreadex", "_localtime64", "free", "malloc", "memchr", "realloc", "strchr", "strcmp",
        "strcspn", "strncmp", "strrchr", "strspn"]),
];

fn main() {
    // This program also stands in for "ar"; see `runtime`.
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some((what, files)) = args.split_first() {
        // It is also asked to list what is inside, which nobody needs.
        if what.starts_with('c') {
            archive(Path::new(&files[0]), &files[1..]);
        }
        return;
    }
    for part in ["Cargo.toml", "Cargo.lock", "include", "lib.rs", "agent.rs", "dict.rs", "guard.rs", "http.rs", "json.rs", "mix.rs", "numbers.rs", "outside.rs", "parallel.rs", "testing.rs", "web.rs", "pool.rs", "serve.rs", "sqlite.rs", "start.rs", "tools.rs", "values.rs"] {
        println!("cargo:rerun-if-changed=runtime/{part}");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/sqlite");
    println!("cargo:rerun-if-env-changed=ZIG");
    let rustc = env::var("RUSTC").unwrap();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let sysroot = Command::new(&rustc).args(["--print", "sysroot"]).output().expect("could not run rustc").stdout;
    let sysroot = PathBuf::from(String::from_utf8(sysroot).unwrap().trim());
    let host = env::var("HOST").unwrap();
    println!("cargo:rustc-env=RITSU_SYSROOT={}", sysroot.display());
    println!("cargo:rustc-env=RITSU_HOST={host}");
    let rustlib = sysroot.join("lib/rustlib");

    let installed: Vec<&str> = TRIPLES.iter().copied().filter(|t| rustlib.join(t).join("lib").is_dir()).collect();
    let builds: Vec<(PathBuf, Child)> = installed
        .iter()
        .map(|triple| {
            let folder = out.join("runtime").join(triple);
            let database = sqlite(triple, &out.join(triple));
            (folder.join(triple).join("release/libritsu_rt.a"), runtime(triple, &folder, database))
        })
        .collect();
    for triple in TRIPLES {
        println!("cargo:rerun-if-changed={}", rustlib.join(triple).display());
    }

    let mut parts = String::from("pub const PARTS: &[(&str, &[(&str, &[u8])])] = &[\n");
    for (triple, (library, mut build)) in installed.iter().zip(builds) {
        assert!(build.wait().unwrap().success(), "the runtime library did not compile for {triple}");
        let folder = out.join(triple);
        fs::create_dir_all(&folder).unwrap();
        // Some systems name it differently.
        let library = if library.is_file() { library } else { library.with_file_name("ritsu_rt.lib") };
        fs::copy(&library, folder.join("libritsu_rt.a")).unwrap();
        let mut files = vec!["libritsu_rt.a".to_string()];
        for name in ["sqlite3.o", "no_sqlite3.o"] {
            if folder.join(name).is_file() {
                files.push(name.into());
            }
        }
        if triple.contains("linux") {
            for name in ["crt1.o", "crti.o", "crtn.o", "libc.a", "libunwind.a"] {
                fs::copy(rustlib.join(triple).join("lib/self-contained").join(name), folder.join(name)).unwrap();
                files.push(name.into());
            }
        }
        if triple.contains("windows") {
            for (library, names) in WINDOWS {
                files.push(import_library(&sysroot, &host, &folder, library, names));
            }
        }
        writeln!(parts, "    ({triple:?}, &[").unwrap();
        for file in files {
            writeln!(parts, "        ({file:?}, include_bytes!({:?})),", folder.join(&file)).unwrap();
        }
        parts.push_str("    ]),\n");
    }
    parts.push_str("];\n");
    fs::write(out.join("parts.rs"), parts).unwrap();
}

/// Start building the runtime for one kind of computer.
fn runtime(triple: &str, target_folder: &Path, database: bool) -> Child {
    let mut cargo = Command::new(env::var("CARGO").unwrap());
    cargo.args(["build", "--release", "--locked", "--manifest-path", "runtime/Cargo.toml", "--target", triple, "--target-dir"]);
    cargo.arg(target_folder);
    // These were meant for the compiler, not for the runtime.
    for variable in ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS", "CARGO_BUILD_TARGET"] {
        cargo.env_remove(variable);
    }
    if !database {
        cargo.env("RUSTFLAGS", "--cfg without_sqlite");
    }
    // The encryption code is partly C. Clang can build that for any system,
    // given the few headers it asks for.
    let name = triple.replace('-', "_");
    if !triple.contains("apple") && env::var_os(format!("CC_{name}")).is_none() {
        let include = env::current_dir().unwrap().join("runtime/include");
        cargo.env(format!("CC_{name}"), "clang");
        cargo.env("CC_SHELL_ESCAPED_FLAGS", "1");
        cargo.env(format!("CFLAGS_{name}"), format!("-ffreestanding -nostdlibinc -DNDEBUG -isystem '{}'", include.display().to_string().replace('\\', "/")));
        // Apple's "ar" is made for Mac files, and newer ones lose the parts of others.
        cargo.env(format!("AR_{name}"), env::current_exe().unwrap());
    }
    cargo.stdout(Stdio::null()).spawn().expect("could not run cargo")
}

/// Compile SQLite for one kind of computer. Apple's clang does it for Macs; for
/// the others it takes Zig, which brings the C headers of each. Without either,
/// programs built for that computer are told there is no SQLite.
fn sqlite(triple: &str, folder: &Path) -> bool {
    fs::create_dir_all(folder).unwrap();
    let object = folder.join("sqlite3.o");
    let _ = fs::remove_file(&object);
    let mut command;
    if triple.contains("apple") {
        // Only a Mac has the headers, and only a Mac builds Mac programs.
        if !cfg!(target_os = "macos") {
            return false;
        }
        command = Command::new("clang");
        command.arg("-target").arg(if triple.starts_with("aarch64") { "arm64-apple-macos11.0" } else { "x86_64-apple-macos10.13" });
    } else {
        let zig = env::var_os("ZIG").unwrap_or("zig".into());
        if !Command::new(&zig).arg("version").output().is_ok_and(|done| done.status.success()) {
            println!("cargo:warning=no Zig (set ZIG to it), so programs for {triple} get no SQLite");
            return false;
        }
        command = Command::new(zig);
        let target = match triple {
            "x86_64-unknown-linux-musl" => "x86_64-linux-musl",
            "aarch64-unknown-linux-musl" => "aarch64-linux-musl",
            _ => "x86_64-windows-gnu",
        };
        command.args(["cc", "-target", target, "-fno-sanitize=all"]);
    }
    command.args([
        "-c", "-O2", "-ffunction-sections", "-fdata-sections", "-fno-stack-protector",
        "-DSQLITE_THREADSAFE=1",
        // "text" is a name and 'text' is text, never one for the other.
        "-DSQLITE_DQS=0",
        "-DSQLITE_DEFAULT_FOREIGN_KEYS=1",
        "-DSQLITE_DEFAULT_MEMSTATUS=0",
        "-DSQLITE_OMIT_LOAD_EXTENSION",
        "-DSQLITE_OMIT_DEPRECATED",
        "-DSQLITE_OMIT_SHARED_CACHE",
    ]);
    let made = command.arg("vendor/sqlite/sqlite3.c").arg("-o").arg(&object).status();
    assert!(made.is_ok_and(|status| status.success()), "SQLite did not compile for {triple}");
    if triple.contains("windows") {
        let mut command = Command::new(env::var_os("ZIG").unwrap_or("zig".into()));
        command.args(["cc", "-target", "x86_64-windows-gnu", "-fno-sanitize=all", "-fno-stack-protector", "-c", "-O2"]);
        let made = command.arg("vendor/sqlite/none.c").arg("-o").arg(folder.join("no_sqlite3.o")).status();
        assert!(made.is_ok_and(|status| status.success()), "the stand-ins for SQLite did not compile");
    }
    true
}

/// Put files in a library, or add them to one. Rust makes a new library of the
/// parts, so the names don't matter and there is no need for a list of what is inside.
fn archive(library: &Path, files: &[String]) {
    const START: &[u8] = b"!<arch>\n";
    let mut all = fs::read(library).unwrap_or(START.to_vec());
    for file in files {
        let part = fs::read(file).unwrap_or_else(|e| panic!("could not read {file}: {e}"));
        // Every part has another name, because its place in the library is part of it.
        let name = format!("{}.o/", all.len());
        let about = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 644, part.len());
        all.extend(about.bytes());
        all.extend(part);
        if all.len() % 2 == 1 {
            all.push(b'\n');
        }
    }
    fs::write(library, all).unwrap();
}

fn import_library(sysroot: &Path, host: &str, folder: &Path, library: &str, names: &[&str]) -> String {
    let def = folder.join(format!("{library}.def"));
    fs::write(&def, format!("LIBRARY {library}.dll\nEXPORTS\n{}\n", names.join("\n"))).unwrap();
    let file = format!("{library}.lib");
    let linker = sysroot.join("lib/rustlib").join(host).join("bin").join(format!("rust-lld{}", env::consts::EXE_SUFFIX));
    let mut command = Command::new(linker);
    // The linker looks for Rust's copy of LLVM here.
    for variable in ["DYLD_LIBRARY_PATH", "LD_LIBRARY_PATH"] {
        command.env(variable, sysroot.join("lib"));
    }
    let status = command
        .args(["-flavor", "link", "/lib", "/machine:x64"])
        .arg(format!("/def:{}", def.display()))
        .arg(format!("/out:{}", folder.join(&file).display()))
        .status()
        .expect("could not run rust-lld");
    assert!(status.success(), "could not describe {library} for Windows");
    file
}
