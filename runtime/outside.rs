//! What a program does with the world outside it: files, the person using it,
//! other programs, and the clock.

use std::io::{BufRead, ErrorKind, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::values::{List, Str, items, list_of, new_text, rt_record_new, text};
use crate::web::use_file;
use crate::{fail, flush, or_fail};

/// What went wrong, without the system's number for it.
pub fn why(error: &std::io::Error) -> String {
    let said = match error.kind() {
        ErrorKind::NotFound => "it is not there".into(),
        ErrorKind::PermissionDenied => "this is not allowed".into(),
        _ => error.to_string(),
    };
    said.split(" (os error").next().unwrap_or_default().trim_end_matches('.').to_string()
}

// ---- files

type Result<T> = std::result::Result<T, String>;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_read(path: *const Str, line: i64) -> *mut Str {
    new_text(&or_fail(read(unsafe { text(path) }), line))
}

/// The bytes in an ordinary file, or -1 for what is there but is not one,
/// like a folder or a pipe. A file that is not there yet has none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_size(path: *const Str, line: i64) -> i64 {
    let path = unsafe { text(path) };
    let size = use_file(path).and_then(|()| match std::fs::metadata(path) {
        Ok(found) if found.is_file() => Ok(found.len() as i64),
        Ok(_) => Ok(-1),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(format!("could not look at {path:?}: {}", why(&e))),
    });
    or_fail(size, line)
}

fn read(path: &str) -> Result<String> {
    use_file(path)?;
    let bytes = std::fs::read(path).map_err(|e| {
        let is_folder = std::path::Path::new(path).is_dir();
        let why = if is_folder { "it is a folder; use file.list".into() } else { why(&e) };
        format!("could not read {path:?}: {why}")
    })?;
    String::from_utf8(bytes).map_err(|_| format!("could not read {path:?}: it is not text"))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_replace(path: *const Str, new: *const Str, line: i64) {
    let (path, new) = unsafe { (text(path), text(new)) };
    or_fail(replace(path, new), line)
}

/// Write the whole text to a new file, and then give it this name. Another
/// name that the old file had, as a hard link, keeps what it held.
fn replace(path: &str, new: &str) -> Result<()> {
    use_file(path)?;
    let problem = |e: std::io::Error| format!("could not write {path:?}: {}", why(&e));
    let old = match std::fs::symlink_metadata(path) {
        Ok(found) if !found.is_file() => return Err(format!("could not write {path:?}: it is not an ordinary file")),
        Ok(found) if found.permissions().readonly() => return Err(format!("could not write {path:?}: this is not allowed")),
        Ok(found) => Some(found),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(problem(e)),
    };
    let folder = std::path::Path::new(path).parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let beside = folder.join(format!(".ritsu-new-{}-{}", std::process::id(), since.as_nanos()));
    // Never one that is there already, so nothing planted under this name is followed.
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create_new(true);
    // While it is written, what goes in place of a file is for its owner only.
    #[cfg(unix)]
    if old.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    }
    // Who may not write a file may not put another in its place either.
    if old.is_some() {
        std::fs::OpenOptions::new().write(true).open(path).map_err(problem)?;
    }
    let mut file = how.open(&beside).map_err(problem)?;
    let done = file
        .write_all(new.as_bytes())
        .and_then(|()| old.as_ref().map_or(Ok(()), |old| keep_as_it_was(&file, old)))
        .and_then(|()| {
            drop(file);
            std::fs::rename(&beside, path)
        });
    done.map_err(|e| {
        let _ = std::fs::remove_file(&beside);
        problem(e)
    })
}

/// Give the new file the group, owner and permissions of the one it replaces.
/// Only an administrator can give a file away, so the owner may become the one
/// who writes. A group with rights of its own has to stay, or others would get them.
fn keep_as_it_was(file: &std::fs::File, old: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, fchown};
        if fchown(file, Some(old.uid()), Some(old.gid())).is_err() {
            // It matters only if the group may do more than anyone may.
            let more_for_group = (old.mode() >> 3) & !old.mode() & 0o7 != 0;
            if let Err(why) = fchown(file, None, Some(old.gid()))
                && more_for_group
            {
                return Err(why);
            }
        }
    }
    // After the owner, which takes some permissions away.
    file.set_permissions(old.permissions())
}

fn write(path: &str, how: &mut std::fs::OpenOptions, what: &str) -> Result<()> {
    use_file(path)?;
    how.create(true).open(path).and_then(|mut file| file.write_all(what.as_bytes())).map_err(|e| {
        let folder = std::path::Path::new(path).parent();
        let no_folder = e.kind() == ErrorKind::NotFound && folder.is_some_and(|f| !f.as_os_str().is_empty() && !f.is_dir());
        let why = if no_folder { "its folder is not there; make it with file.make_folder".into() } else { why(&e) };
        format!("could not write {path:?}: {why}")
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_write(path: *const Str, what: *const Str, line: i64) {
    or_fail(unsafe { write(text(path), std::fs::OpenOptions::new().write(true).truncate(true), text(what)) }, line);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_append(path: *const Str, what: *const Str, line: i64) {
    or_fail(unsafe { write(text(path), std::fs::OpenOptions::new().append(true), text(what)) }, line);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_exists(path: *const Str) -> u8 {
    // It can't say why not, so then it only looks.
    let _ = use_file(unsafe { text(path) });
    u8::from(std::path::Path::new(unsafe { text(path) }).exists())
}

/// The names of what is in a folder, sorted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_list(path: *const Str, line: i64) -> *mut List {
    let path = unsafe { text(path) };
    let found = use_file(path).and_then(|()| std::fs::read_dir(path).map_err(|e| format!("could not list {path:?}: {}", why(&e))));
    let mut names: Vec<String> = or_fail(found, line).flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    names.sort_unstable();
    list_of(names.iter().map(|name| new_text(name) as u64).collect())
}

/// Delete a file or an empty folder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_delete(path: *const Str, line: i64) {
    let path = unsafe { text(path) };
    or_fail(use_file(path), line);
    // What a link points to is left alone.
    let is_folder = std::fs::symlink_metadata(path).is_ok_and(|about| about.is_dir());
    let done = if is_folder { std::fs::remove_dir(path) } else { std::fs::remove_file(path) };
    let done = done.map_err(|e| {
        let full = is_folder && std::fs::read_dir(path).is_ok_and(|mut found| found.next().is_some());
        let why = if full { "this folder is not empty".into() } else { why(&e) };
        format!("could not delete {path:?}: {why}")
    });
    or_fail(done, line);
}

/// Where a path really leads: all of it, after following links. The last part
/// does not have to be there yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_real(path: *const Str, line: i64) -> *mut Str {
    new_text(&or_fail(real(unsafe { text(path) }), line))
}

fn real(path: &str) -> Result<String> {
    let problem = |why: String| format!("could not find out where {path:?} leads: {why}");
    let whole = match std::fs::canonicalize(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let own = std::path::Path::new(path);
            let is_link = std::fs::symlink_metadata(path).is_ok();
            // "a/" and "a/.." need an "a".
            let name = own.file_name().filter(|_| !is_link && !path.ends_with(['/', std::path::MAIN_SEPARATOR]));
            let name = name.ok_or_else(|| problem(why(&e)))?;
            let folder = own.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
            std::fs::canonicalize(folder).map_err(|_| problem("its folder is not there".into()))?.join(name)
        }
        found => found.map_err(|e| problem(why(&e)))?,
    };
    let whole = whole.to_str().ok_or_else(|| problem("its name is not text".into()))?;
    if !cfg!(windows) {
        return Ok(whole.into());
    }
    // Windows has a way of its own to write these.
    let plain = whole.strip_prefix(r"\\?\UNC\").map(|rest| format!(r"\\{rest}"));
    let plain = plain.unwrap_or_else(|| whole.strip_prefix(r"\\?\").unwrap_or(whole).into());
    Ok(plain.replace('\\', "/"))
}

/// Make a folder, and those around it. It may be there already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_file_make_folder(path: *const Str, line: i64) {
    let path = unsafe { text(path) };
    or_fail(use_file(path), line);
    or_fail(std::fs::create_dir_all(path).map_err(|e| format!("could not make the folder {path:?}: {}", why(&e))), line);
}

// ---- the person using the program

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_input(prompt: *const Str, line: i64) -> *mut Str {
    // What a program that serves an AI app reads is the app talking.
    if crate::serve::is_serving() {
        or_fail(Err::<(), String>("there is no one to ask while serving an AI app".into()), line);
    }
    // In parallel work, what is asked must be on the screen before anything is
    // read, or the person would answer a question they can't see.
    if !crate::parallel::wait_for_turn() {
        or_fail(Err::<(), String>("input() can't be used in parallel work inside other parallel work, or after some of it failed".into()), line);
    }
    say!("{}", unsafe { text(prompt) });
    flush();
    new_text(&or_fail(read_line(), line))
}

fn read_line() -> Result<String> {
    let mut found = Vec::new();
    let count = std::io::stdin().lock().read_until(b'\n', &mut found).map_err(|e| format!("could not read the input: {}", why(&e)))?;
    if count == 0 {
        return Err("there is no more input".into());
    }
    let found = String::from_utf8_lossy(&found);
    let found = found.strip_suffix('\n').unwrap_or(&found);
    Ok(found.strip_suffix('\r').unwrap_or(found).to_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_args() -> *mut List {
    list_of(crate::start::args().iter().map(|arg| new_text(arg) as u64).collect())
}

// ---- other programs

/// Run another program and wait for it. Gives back a group: status, out, err.
/// After `seconds`, if that is more than 0, the program and what it started are
/// stopped. Of what it prints, the last `keep` bytes are kept, or all if 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_run(command: *const List, input: *const Str, seconds: f64, keep: i64, line: i64) -> *mut u64 {
    let done = or_fail(unsafe { run(command, text(input), seconds, keep) }, line);
    let group = rt_record_new(3);
    let said = |bytes: &[u8]| new_text(&String::from_utf8_lossy(bytes)) as u64;
    unsafe {
        group.write(i64::from(done.status) as u64);
        group.add(1).write(said(&done.out));
        group.add(2).write(said(&done.err));
    }
    group
}

struct Done {
    status: i32,
    out: Vec<u8>,
    err: Vec<u8>,
}

unsafe fn run(command: *const List, input: &str, seconds: f64, keep: i64) -> Result<Done> {
    let words: Vec<&str> = unsafe { items(command).iter().map(|word| text(*word as *const Str)).collect() };
    let (name, args) = words.split_first().ok_or("this list is empty; its first word is the program to run")?;
    let problem = |e| format!("could not run {name:?}: {}", why(&e));
    let limit = match seconds {
        s if s == 0.0 => None,
        s => Some(Duration::try_from_secs_f64(s).map_err(|_| format!("{s} is not a number of seconds to wait"))?),
    };
    let keep = usize::try_from(keep).map_err(|_| format!("can't keep {keep} bytes"))?;
    let started = Command::new(name).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = started.map_err(problem)?;
    let input = input.to_string();
    let pipe = child.stdin.take();
    // On its own thread, because the program may write a lot before it has read everything.
    let writer = std::thread::spawn(move || pipe.map(|mut pipe| pipe.write_all(input.as_bytes())));
    let (out, out_ended) = collect(child.stdout.take(), keep);
    let (err, err_ended) = collect(child.stderr.take(), keep);
    let started = Instant::now();
    let (mut late, mut all_stopped) = (false, true);
    let status = match limit {
        None => child.wait().map_err(problem)?,
        Some(limit) => {
            let mut rest = Duration::from_millis(1);
            loop {
                if let Some(status) = child.try_wait().map_err(problem)? {
                    break status;
                }
                if started.elapsed() >= limit {
                    late = true;
                    all_stopped = stop(&mut child);
                    break child.wait().map_err(problem)?;
                }
                std::thread::sleep(rest);
                rest = (rest * 2).min(Duration::from_millis(50));
            }
        }
    };
    // Something it left running may hold the pipes open. With a limit, that is
    // given a moment and no more.
    match limit {
        None => {
            let _ = out_ended.recv();
            let _ = err_ended.recv();
            let _ = writer.join();
        }
        Some(limit) => {
            let until = limit.min(Duration::from_secs(1));
            let end = Instant::now() + until;
            let _ = out_ended.recv_timeout(until);
            let _ = err_ended.recv_timeout(end.saturating_duration_since(Instant::now()));
        }
    }
    let taken = |kept: &Kept| {
        // Taken, so that a reader still at work stops and keeps no more.
        let mut all = kept.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or_default();
        tail(&mut all, keep);
        all
    };
    let mut done = Done { status: status.code().unwrap_or(-1), out: taken(&out), err: taken(&err) };
    if late {
        done.status = -1;
        let left = if all_stopped { "" } else { "; what it started may still be running" };
        done.err.extend(format!("\n(stopped after {seconds} seconds{left})\n").into_bytes());
    }
    Ok(done)
}

/// What has been read so far, until it is taken.
type Kept = Mutex<Option<Vec<u8>>>;

/// Keep only the last `keep` bytes, without a letter cut in half at the front.
fn tail(bytes: &mut Vec<u8>, keep: usize) {
    if keep == 0 || bytes.len() <= keep {
        return;
    }
    let mut from = bytes.len() - keep;
    while from < bytes.len() && bytes[from] & 0xC0 == 0x80 {
        from += 1;
    }
    bytes.drain(..from);
}

/// Read what a program prints on a thread of its own, into memory that never
/// holds much more than is kept. The receiver hears when there is no more.
fn collect(pipe: Option<impl Read + Send + 'static>, keep: usize) -> (Arc<Kept>, Receiver<()>) {
    let kept = Arc::new(Mutex::new(Some(Vec::new())));
    let (ended, end) = channel();
    let into = kept.clone();
    std::thread::spawn(move || {
        let Some(mut pipe) = pipe else { return };
        let mut part = [0; 16 * 1024];
        loop {
            match pipe.read(&mut part) {
                Ok(0) => break,
                Ok(count) => {
                    let mut all = into.lock().unwrap_or_else(PoisonError::into_inner);
                    // Nobody wants more. Closing the pipe tells the writer.
                    let Some(all) = all.as_mut() else { break };
                    all.extend_from_slice(&part[..count]);
                    // Cut only when it has doubled, so each byte moves once or so.
                    if keep > 0 && all.len() > keep.saturating_mul(2) {
                        tail(all, keep);
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = ended.send(());
    });
    (kept, end)
}

/// Stop a program, and the programs that it started. False if those could not
/// be found.
fn stop(child: &mut std::process::Child) -> bool {
    let id = child.id();
    let all = if cfg!(windows) {
        Command::new("taskkill").args(["/T", "/F", "/PID", &id.to_string()]).output().is_ok_and(|done| done.status.success())
    } else if let Some(pairs) = processes() {
        let mut found = vec![id];
        let mut at = 0;
        while at < found.len() {
            let parent = found[at];
            found.extend(pairs.iter().filter(|(child, of)| *of == parent && !found.contains(child)).map(|(child, _)| *child).collect::<Vec<_>>());
            at += 1;
        }
        let _ = child.kill();
        found.len() == 1 || Command::new("kill").arg("-9").args(found[1..].iter().map(u32::to_string)).output().or_else(|_| {
            Command::new("/bin/kill").arg("-9").args(found[1..].iter().map(u32::to_string)).output()
        }).is_ok()
    } else {
        false
    };
    let _ = child.kill();
    all
}

/// Every process that runs, each with the one that started it.
fn processes() -> Option<Vec<(u32, u32)>> {
    // Linux says it in files, also where there is no "ps".
    if let Ok(folder) = std::fs::read_dir("/proc") {
        let pairs: Vec<(u32, u32)> = folder
            .flatten()
            .filter_map(|entry| {
                let id = entry.file_name().to_str()?.parse().ok()?;
                let about = std::fs::read_to_string(entry.path().join("stat")).ok()?;
                // The name, in brackets, may hold anything.
                let parent = about.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
                Some((id, parent))
            })
            .collect();
        if !pairs.is_empty() {
            return Some(pairs);
        }
    }
    let list = Command::new("ps").args(["-A", "-o", "pid=", "-o", "ppid="]).output().ok().filter(|done| done.status.success())?;
    let list = String::from_utf8_lossy(&list.stdout);
    Some(list
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
        })
        .collect())
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_exit(code: i64, _line: i64) -> ! {
    crate::guard::exit(code);
    flush();
    std::process::exit(code as i32)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_fail_with(why: *const Str, line: i64) -> ! {
    fail(line, unsafe { text(why) })
}

// ---- time

/// Seconds since the start of 1970.
#[unsafe(no_mangle)]
pub extern "C" fn rt_time_now() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_secs_f64(),
        Err(before) => -before.duration().as_secs_f64(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_time_sleep(seconds: f64, line: i64) {
    flush();
    match Duration::try_from_secs_f64(seconds) {
        Ok(time) => {
            let _resting = crate::web::rest();
            std::thread::sleep(time);
        }
        Err(_) => fail(line, format!("can't wait for {seconds:?} seconds")),
    }
}

/// A moment as text, like 2026-12-30 14:05:09, in the time of Greenwich (UTC).
#[unsafe(no_mangle)]
pub extern "C" fn rt_time_text(moment: f64, line: i64) -> *mut Str {
    // From the year 1 to 9999.
    if !(-62_135_596_800.0..253_402_300_800.0).contains(&moment) {
        fail(line, format!("{moment:?} is not a moment that can be shown"));
    }
    let seconds = moment.floor() as i64;
    let (year, month, day) = date(seconds.div_euclid(86400));
    new_text(&format!("{year:04}-{month:02}-{day:02} {}", clock(seconds)))
}

fn clock(seconds: i64) -> String {
    let rest = seconds.rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", rest / 3600, rest / 60 % 60, rest % 60)
}

/// The way HTTP writes a moment, like Wed, 30 Dec 2026 14:05:09 GMT.
pub fn web_date(seconds: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = seconds.div_euclid(86400);
    let (year, month, day) = date(days);
    let (name, month) = (DAYS[days.rem_euclid(7) as usize], MONTHS[month as usize - 1]);
    format!("{name}, {day:02} {month} {year:04} {} GMT", clock(seconds))
}

/// Year, month and day of a number of days since the start of 1970.
fn date(day: i64) -> (i64, i64, i64) {
    // Counting years from the first of March puts the odd day at the end.
    let day = day + 719_468;
    let (era, day) = (day.div_euclid(146_097), day.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
