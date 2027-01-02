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
    ("msvcrt", &["acos", "asin", "atan", "atan2", "cos", "exp", "floor", "fmod", "log", "log10", "pow", "sin", "sqrt", "tan", "memcmp", "memcpy", "memmove", "memset", "strlen", "wcslen"]),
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
    for part in ["Cargo.toml", "Cargo.lock", "include", "lib.rs", "agent.rs", "dict.rs", "guard.rs", "http.rs", "json.rs", "mix.rs", "numbers.rs", "outside.rs", "pool.rs", "serve.rs", "start.rs", "tools.rs", "values.rs"] {
        println!("cargo:rerun-if-changed=runtime/{part}");
    }
    println!("cargo:rerun-if-changed=build.rs");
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
            (folder.join(triple).join("release/libritsu_rt.a"), runtime(triple, &folder))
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
fn runtime(triple: &str, target_folder: &Path) -> Child {
    let mut cargo = Command::new(env::var("CARGO").unwrap());
    cargo.args(["build", "--release", "--locked", "--manifest-path", "runtime/Cargo.toml", "--target", triple, "--target-dir"]);
    cargo.arg(target_folder);
    // These were meant for the compiler, not for the runtime.
    for variable in ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS", "CARGO_BUILD_TARGET"] {
        cargo.env_remove(variable);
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
