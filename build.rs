//! Compile the runtime library once for each kind of computer whose Rust parts
//! are installed, so the compiler can carry them inside itself.
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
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
            "WriteFileEx", "SleepEx", "CreateMutexA", "ReleaseMutex", "lstrlenW",
            // Files, folders, time and threads.
            "AcquireSRWLockExclusive", "AcquireSRWLockShared", "CancelIo", "CopyFileExW", "CreateDirectoryW",
            "CreateEventW", "CreateHardLinkW", "CreateSymbolicLinkW", "CreateThread", "DeleteFileW", "DeviceIoControl",
            "FindClose", "FindFirstFileExW", "FindNextFileW", "FlushFileBuffers", "FreeEnvironmentStringsW",
            "GetCommandLineW", "GetEnvironmentStringsW", "GetFileAttributesW", "GetFileSizeEx", "GetFileType",
            "GetFinalPathNameByHandleW", "GetOverlappedResult", "GetSystemInfo", "GetSystemTimeAsFileTime",
            "GetSystemTimePreciseAsFileTime", "GetTempPathW", "LockFileEx", "MoveFileExW", "QueryPerformanceFrequency",
            "ReadConsoleW", "ReadFile", "ReadFileEx", "ReleaseSRWLockExclusive", "ReleaseSRWLockShared", "RemoveDirectoryW",
            "SetCurrentDirectoryW", "SetEnvironmentVariableW", "SetFileAttributesW", "SetFileInformationByHandle",
            "SetFilePointerEx", "SetFileTime", "SetHandleInformation", "SwitchToThread", "TryAcquireSRWLockExclusive",
            "TryAcquireSRWLockShared", "UnlockFile",
        ],
    ),
    (
        "ntdll",
        &[
            "NtCreateFile", "NtQueryVolumeInformationFile", "NtReadFile", "NtWriteFile", "RtlCaptureContext", "RtlLookupFunctionEntry", "RtlNtStatusToDosError",
            "RtlVirtualUnwind", "__C_specific_handler",
        ],
    ),
    ("api-ms-win-core-synch-l1-2-0", &["WaitOnAddress", "WakeByAddressAll", "WakeByAddressSingle"]),
    ("msvcrt", &["floor", "fmod", "memcmp", "memcpy", "memmove", "memset", "strlen"]),
];

fn main() {
    println!("cargo:rerun-if-changed=runtime");
    println!("cargo:rerun-if-changed=build.rs");
    let rustc = env::var("RUSTC").unwrap();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let sysroot = Command::new(&rustc).args(["--print", "sysroot"]).output().expect("could not run rustc").stdout;
    let sysroot = PathBuf::from(String::from_utf8(sysroot).unwrap().trim());
    let host = env::var("HOST").unwrap();
    println!("cargo:rustc-env=RITSU_SYSROOT={}", sysroot.display());
    println!("cargo:rustc-env=RITSU_HOST={host}");
    let rustlib = sysroot.join("lib/rustlib");

    let mut parts = String::from("pub const PARTS: &[(&str, &[(&str, &[u8])])] = &[\n");
    for triple in TRIPLES {
        println!("cargo:rerun-if-changed={}", rustlib.join(triple).display());
        if !rustlib.join(triple).join("lib").is_dir() {
            continue;
        }
        let folder = out.join(triple);
        fs::create_dir_all(&folder).unwrap();
        runtime(&rustc, triple, &folder.join("libritsu_rt.a"));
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

fn runtime(rustc: &str, triple: &str, out: &Path) {
    let status = Command::new(rustc)
        .args(["--edition", "2024", "--crate-type", "staticlib", "--crate-name", "ritsu_rt"])
        .args(["-C", "opt-level=3", "-C", "panic=abort", "-C", "strip=debuginfo", "-C", "lto=fat", "-C", "codegen-units=1"])
        .args(["--target", triple, "-o"])
        .arg(out)
        .arg("runtime/lib.rs")
        .status()
        .expect("could not run rustc");
    assert!(status.success(), "the runtime library did not compile for {triple}");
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
