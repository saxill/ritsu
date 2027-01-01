//! "parallel": running functions of the program at the same time.
//!
//! The result is the same as that of running them one after the other: values
//! are put together in order, and so is what they print. If some of them fail,
//! only the first one in that order counts, and nothing after it is shown. The
//! same goes for random numbers: each piece of work has its own row of them.
//!
//! The thread that asks for this does its share of the work, and the others
//! end with it. They only look at the values they are given.

use std::cell::{Cell, UnsafeCell};
use std::io::Write;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::guard::{self, End, Failure, Run, Way};
use crate::pool::{self, Links};
use crate::values::{self, Kind, List, Str};
use crate::{dict, fail, numbers, serve, start, web};

/// A loop is cut into at most this many pieces. It is the same everywhere, so
/// that adding up floats gives the same result on every computer.
const PIECES: usize = 256;
/// Even with fewer processors, so that waiting for the web goes faster.
const LEAST_THREADS: usize = 16;
/// As much as the program's first thread has.
const STACK: usize = 64 * 1024 * 1024;

/// Must match `parallel` in src/codegen.rs, as must `Loop`.
#[repr(C)]
pub struct Job {
    run: Run,
    inputs: *const u64,
    results: *mut u64,
    /// How many results there are.
    count: usize,
}

#[repr(C)]
pub struct Loop<'a> {
    job: Job,
    input_count: usize,
    kinds: *const &'a Kind,
    /// Null if the loop goes through numbers.
    list: *const List,
    start: i64,
    end: i64,
}

/// One piece of work: gives back the address of its results.
type Work<'a> = dyn Fn(usize) -> Result<*mut u64, Failure> + 'a;

struct Team<'a> {
    count: usize,
    work: &'a Work<'a>,
    /// The next piece that nobody has started on.
    next: AtomicUsize,
    /// The first piece that failed. Nothing after it has to be done.
    failed: AtomicUsize,
    /// The first piece that is not done yet. What it prints can be shown.
    turn: AtomicUsize,
    state: Mutex<State>,
    /// This runs inside a piece of another team, so what is printed goes there.
    is_inner: bool,
    /// Something further out goes on if this fails, so memory has to be freed.
    is_guarded: bool,
    random: u64,
    /// The page this is done for, if it is for one.
    visit: *const web::Visit,
}

// The work only looks at what the pieces share.
unsafe impl Sync for Team<'_> {}

#[derive(Default)]
struct State {
    results: Vec<Option<Result<*mut u64, Failure>>>,
    /// What was printed by pieces that are done, until it is their turn.
    said: Vec<Option<Vec<u8>>>,
    /// What each piece says about the page it is for.
    changes: Vec<Vec<web::Change>>,
    /// What was shown so far, for an inner team.
    shown: Vec<u8>,
    /// What the helpers made and freed.
    counts: (u64, u64),
    rings: Vec<Ring>,
}

/// Every piece of memory that a helper leaves behind.
struct Ring(Box<UnsafeCell<Links>>);

unsafe impl Send for State {}

/// The piece of work a thread is busy with, and what it has printed.
struct Voice<'a> {
    team: &'a Team<'a>,
    piece: usize,
    said: Vec<u8>,
    changes: Vec<web::Change>,
}

thread_local! {
    static VOICE: Cell<*mut Voice<'static>> = const { Cell::new(null_mut()) };
}

/// How many threads are helping right now.
static HELPERS: AtomicUsize = AtomicUsize::new(0);

/// Whether this thread is busy with a piece of parallel work.
pub fn is_piece() -> bool {
    !VOICE.get().is_null()
}

/// Print something for a piece of work.
pub fn say(what: std::fmt::Arguments) {
    if let Some(voice) = unsafe { VOICE.get().as_mut() } {
        let _ = voice.said.write_fmt(what);
    }
}

/// Keep what a piece of work says about the page. Gives it back if this
/// thread is not busy with one.
pub fn keep(change: web::Change) -> Option<web::Change> {
    match unsafe { VOICE.get().as_mut() } {
        Some(voice) => {
            voice.changes.push(change);
            None
        }
        None => Some(change),
    }
}

/// Wait until what this piece of work prints goes to the screen. Gives false
/// if it never will.
pub fn wait_for_turn() -> bool {
    let Some(voice) = (unsafe { VOICE.get().as_mut() }) else { return true };
    if voice.team.is_inner {
        return false;
    }
    // Every piece before this one has been started, so this ends.
    loop {
        if voice.team.turn.load(Ordering::Acquire) == voice.piece {
            return true;
        }
        if voice.team.failed.load(Ordering::Relaxed) < voice.piece {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Show what a piece of work has printed so far, if it is its turn.
pub fn show() {
    if let Some(voice) = unsafe { VOICE.get().as_mut() } {
        if voice.team.turn.load(Ordering::Acquire) == voice.piece {
            voice.team.show(&voice.said, None);
            voice.said.clear();
        }
    }
}

impl<'a> Team<'a> {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn show(&self, what: &[u8], state: Option<&mut State>) {
        if what.is_empty() {
            return;
        }
        if self.is_inner {
            match state {
                Some(state) => state.shown.extend_from_slice(what),
                None => self.state().shown.extend_from_slice(what),
            }
        } else if serve::is_serving() {
            let _ = std::io::stderr().write_all(what);
        } else if !web::say(what) {
            let _ = std::io::stdout().write_all(what);
        }
    }

    /// Do pieces of work until there are none left.
    fn help(&self) {
        loop {
            let piece = self.next.fetch_add(1, Ordering::Relaxed);
            if piece >= self.count || piece > self.failed.load(Ordering::Relaxed) {
                return;
            }
            numbers::use_row(self.random, piece as u64);
            let mut voice = Voice { team: self, piece, said: Vec::new(), changes: Vec::new() };
            let outside = VOICE.replace((&raw mut voice).cast());
            let result = (self.work)(piece);
            VOICE.set(outside);
            self.done(piece, voice, result);
        }
    }

    fn done(&self, piece: usize, voice: Voice, result: Result<*mut u64, Failure>) {
        let Voice { said, changes, .. } = voice;
        let mut state = self.state();
        state.changes[piece] = changes;
        if result.is_err() {
            self.failed.fetch_min(piece, Ordering::Relaxed);
        }
        state.results[piece] = Some(result);
        state.said[piece] = Some(said);
        let mut turn = self.turn.load(Ordering::Relaxed);
        while let Some(said) = state.said.get_mut(turn).and_then(Option::take) {
            self.show(&said, Some(&mut state));
            // Nothing after a failure is ever shown.
            turn = if turn == self.failed.load(Ordering::Relaxed) { usize::MAX } else { turn + 1 };
        }
        self.turn.store(turn, Ordering::Release);
    }

    /// What another thread does.
    fn helper(&self) {
        pool::enter();
        let _stack = start::Spare::new();
        let _working = web::work_for(self.visit);
        let ring = Ring(Box::new(UnsafeCell::new(pool::new_ring())));
        if self.is_guarded {
            unsafe { pool::use_ring(ring.0.get()) };
        }
        self.help();
        unsafe { pool::use_ring(null_mut()) };
        let (made, freed) = pool::leave();
        let mut state = self.state();
        state.counts.0 += made;
        state.counts.1 += freed;
        if self.is_guarded {
            state.rings.push(ring);
        }
    }
}

/// Do this many pieces of work. Gives back all results, or what went wrong first.
fn run_all(count: usize, work: &Work) -> Result<Vec<*mut u64>, Failure> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let (random, row) = numbers::new_row();
    let mut state = State::default();
    state.results.resize_with(count, || None);
    state.said.resize_with(count, || None);
    state.changes.resize_with(count, Vec::new);
    let team = Team {
        count,
        work,
        next: AtomicUsize::new(0),
        failed: AtomicUsize::new(usize::MAX),
        turn: AtomicUsize::new(0),
        state: Mutex::new(state),
        is_inner: is_piece(),
        is_guarded: pool::has_ring(),
        random,
        visit: web::visit(),
    };
    let mut helped = None;
    let most = std::thread::available_parallelism().map_or(1, |n| n.get()).max(LEAST_THREADS);
    std::thread::scope(|scope| {
        for _ in 1..count.min(most) {
            // Work inside work can ask for a great many threads.
            if HELPERS.load(Ordering::Relaxed) >= 4 * most || team.next.load(Ordering::Relaxed) >= count {
                break;
            }
            let helper = || {
                team.helper();
                HELPERS.fetch_sub(1, Ordering::Relaxed);
            };
            HELPERS.fetch_add(1, Ordering::Relaxed);
            if std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, helper).is_err() {
                HELPERS.fetch_sub(1, Ordering::Relaxed);
                break;
            }
        }
        team.help();
        helped = Some(web::wait_for_helpers());
    });
    drop(helped);
    numbers::go_on(row);
    let mut state = team.state.into_inner().unwrap_or_else(PoisonError::into_inner);
    pool::finished(state.counts);
    for ring in &state.rings {
        unsafe { pool::take_over(ring.0.get()) };
    }
    let last = team.failed.into_inner();
    state.changes.into_iter().take(last.saturating_add(1)).flatten().for_each(web::change);
    if team.is_inner {
        let shown = std::mem::take(&mut state.shown);
        say(format_args!("{}", String::from_utf8_lossy(&shown)));
        show();
    }
    let mut results = Vec::with_capacity(count);
    for result in state.results.into_iter().flatten() {
        results.push(result?);
    }
    Ok(results)
}

/// End the program, or the "try" around this, because a piece of work failed.
fn pass_on(failure: Failure) -> ! {
    let Failure { line, what, end } = failure;
    match end {
        End::Failed => fail(line, what),
        End::Exit(code) => crate::outside::rt_exit(code, line),
        End::Stop(reply) => {
            guard::stop(*reply);
            fail(line, "this only works in a page")
        }
    }
}

/// Run different functions at the same time.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_parallel(jobs: *const Job, count: usize) {
    unsafe {
        let jobs = std::slice::from_raw_parts(jobs, count);
        let way = Way::Piece { is_guarded: pool::has_ring() };
        let work = |piece: usize| guard::run(jobs[piece].run, jobs[piece].inputs, way).map(|made| made.cast::<u64>());
        let made = run_all(count, &work);
        match made {
            Ok(made) => {
                for (job, made) in jobs.iter().zip(made).filter(|(job, _)| job.count > 0) {
                    std::ptr::copy_nonoverlapping(made, job.results, job.count);
                    values::free_record(made, job.count);
                }
            }
            Err(failure) => pass_on(failure),
        }
    }
}

/// Run the rounds of a loop at the same time.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_parallel_for(at: &Loop, line: i64) {
    if !unsafe { run_loop(at) } {
        fail(line, "the number is too big for an int");
    }
}

/// Gives false if a sum got too big.
unsafe fn run_loop(at: &Loop) -> bool {
    unsafe {
        let count = match at.list.as_ref() {
            Some(list) => values::items(list).len() as u64,
            None if at.end > at.start => at.end.wrapping_sub(at.start) as u64,
            None => 0,
        };
        let pieces = count.min(PIECES as u64) as usize;
        let given = std::slice::from_raw_parts(at.job.inputs, at.input_count);
        let way = Way::Piece { is_guarded: pool::has_ring() };
        let work = |piece: usize| {
            let border = |piece: usize| (u128::from(count) * piece as u128 / pieces as u128) as u64;
            let (first, end) = (border(piece), border(piece + 1));
            let mut inputs = given.to_vec();
            let part;
            match at.list.as_ref() {
                Some(list) => {
                    part = values::view(list, first as usize, end as usize);
                    inputs.extend([(&raw const part) as u64, first]);
                }
                None => inputs.extend([first, end].map(|n| at.start.wrapping_add(n as i64) as u64)),
            }
            guard::run(at.job.run, inputs.as_ptr(), way).map(|made| made.cast::<u64>())
        };
        let made = match run_all(pieces, &work) {
            Ok(made) => made,
            Err(failure) => pass_on(failure),
        };
        let kinds = std::slice::from_raw_parts(at.kinds, at.job.count);
        let results = std::slice::from_raw_parts_mut(at.job.results, at.job.count);
        for (result, kind) in results.iter_mut().zip(kinds) {
            *result = match kind.tag {
                3 => values::new_text("") as u64,
                4 => values::list_of(Vec::new()) as u64,
                6 => dict::rt_dict_new(0) as u64,
                _ => 0,
            };
        }
        let mut fits = true;
        for made in made.into_iter().filter(|_| at.job.count > 0) {
            for (i, (result, kind)) in results.iter_mut().zip(kinds).enumerate() {
                fits &= add(result, made.add(i).read(), kind);
            }
            values::free_record(made, at.job.count);
        }
        fits
    }
}

/// Add what one piece of work made to the result. Uses it up.
unsafe fn add(to: &mut u64, more: u64, kind: &Kind) -> bool {
    unsafe {
        match kind.tag {
            0 => match (*to as i64).checked_add(more as i64) {
                Some(sum) => *to = sum as u64,
                None => return false,
            },
            1 => *to = (f64::from_bits(*to) + f64::from_bits(more)).to_bits(),
            3 => {
                let more = more as *mut Str;
                *to = values::join(*to as *mut Str, values::text(more), true) as u64;
                values::free_str(more);
            }
            4 => values::rt_list_extend(*to as *mut List, more as *mut List, kind.item(), 1),
            _ => dict::add_all(*to as *mut dict::Dict, more as *mut dict::Dict, kind),
        }
        true
    }
}
