use std::fs;
use std::path::Path;
use std::process::Command;

/// Building must never write the program over the source it was built from.
#[test]
fn building_does_not_overwrite_the_source() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("overwrite");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for args in [vec!["build", "noext"], vec!["build", "a.rit", "-o", "./a.rit"]] {
        let source = dir.join(args[1]);
        fs::write(&source, "print(1)\n").unwrap();
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(&args).current_dir(&dir).output().unwrap();
        assert!(!done.status.success(), "{args:?} was accepted");
        assert_eq!(fs::read(&source).unwrap(), b"print(1)\n", "{args:?} changed the source");
    }
}

/// Copies are the hidden cost of the memory design, so they can be listed.
#[test]
fn copies_are_listed_by_line() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("copies");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("c.rit");
    fs::write(&source, "a = [1, 2]\nb = a\nb.add(3)\nprint(a)\nc = b\nprint(c)\n").unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["build", "--copies", "c.rit"]).current_dir(&dir).output().unwrap();
    assert!(done.status.success());
    assert_eq!(String::from_utf8_lossy(&done.stdout), "line 2: copies a list[int]\n");
}

fn build_for(target: &str, out: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(out);
    let _ = fs::remove_file(&out);
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu"))
        .arg("build")
        .arg(root.join("tests/programs/groups.rit"))
        .args(["--for", target, "-o"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    fs::read(&out).unwrap()
}

fn number(bytes: &[u8], at: usize, size: usize) -> u64 {
    bytes[at..at + size].iter().rev().fold(0, |n, b| n << 8 | u64::from(*b))
}

/// A Linux program must not need anything installed: no loader (PT_INTERP, 3)
/// and no shared libraries (PT_DYNAMIC, 2).
#[test]
fn linux_programs_stand_alone() {
    let elf = build_for("linux", "groups-linux");
    assert_eq!(&elf[..5], b"\x7fELF\x02");
    assert_eq!(number(&elf, 18, 2), 62, "not x86-64");
    let (table, size, count) = (number(&elf, 32, 8) as usize, number(&elf, 54, 2) as usize, number(&elf, 56, 2) as usize);
    let kinds: Vec<u64> = (0..count).map(|i| number(&elf, table + i * size, 4)).collect();
    assert!(!kinds.contains(&3) && !kinds.contains(&2), "needs shared libraries: {kinds:?}");
}

/// A Windows program may only need libraries that every Windows has.
#[test]
fn windows_programs_use_only_what_windows_has() {
    let exe = build_for("windows", "groups.exe");
    assert_eq!(&exe[..2], b"MZ");
    let pe = number(&exe, 0x3c, 4) as usize;
    assert_eq!(&exe[pe..pe + 4], b"PE\0\0");
    assert_eq!(number(&exe, pe + 4, 2), 0x8664, "not x86-64");
    let text = String::from_utf8_lossy(&exe).to_lowercase();
    let mut needs: Vec<&str> = text.split('\0').filter(|t| t.ends_with(".dll") && t.len() < 40).collect();
    needs.sort_unstable();
    needs.dedup();
    let known = ["kernel32.dll", "msvcrt.dll", "ntdll.dll", "api-ms-win-core-synch-l1-2-0.dll", "ws2_32.dll", "userenv.dll", "bcryptprimitives.dll"];
    assert!(needs.contains(&"kernel32.dll") && needs.iter().all(|n| known.contains(n)), "{needs:?}");
}

#[test]
fn an_unknown_computer_is_refused() {
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["build", "a.rit", "--for", "toaster"]).output().unwrap();
    assert!(!done.status.success());
    let message = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(message.starts_with("ritsu can't build for \"toaster\"; choose mac, mac-arm, linux, linux-arm or windows"), "{message}");
}
