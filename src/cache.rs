//! Machine code for the functions of a program: made on many threads, and kept
//! so that building again makes only what changed. Nothing about keeping it can
//! stop a build: a cache that cannot be read or written is the same as none.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cranelift_codegen::binemit::Reloc;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::{ExternalName, Function, KnownSymbol, LibCall, UserExternalNameRef};
use cranelift_codegen::isa::TargetIsa;
use cranelift_codegen::{Context, RelocTarget};
use cranelift_module::{FuncId, ModuleReloc, ModuleRelocTarget};

/// The machine code of one function.
#[derive(Clone)]
pub struct Code {
    pub alignment: u64,
    pub bytes: Vec<u8>,
    addresses: Vec<Address>,
}

/// A place in the code where an address is still to be written.
#[derive(Clone)]
struct Address {
    offset: u32,
    kind: Reloc,
    to: To,
    addend: i64,
}

#[derive(Clone)]
enum To {
    /// A function or data, by its number among those this function mentions.
    Name(u32),
    Library(LibCall),
    Known(KnownSymbol),
    /// Somewhere in this same function.
    Here(u32),
}

/// The kinds of address that can be kept. Code with any other is made each time.
const KINDS: &[Reloc] = &[
    Reloc::Abs4,
    Reloc::Abs8,
    Reloc::X86PCRel4,
    Reloc::X86CallPCRel4,
    Reloc::X86CallPLTRel4,
    Reloc::X86GOTPCRel4,
    Reloc::X86SecRel,
    Reloc::Arm64Call,
    Reloc::Aarch64AdrGotPage21,
    Reloc::Aarch64Ld64GotLo12Nc,
    Reloc::Aarch64AdrPrelPgHi21,
    Reloc::Aarch64AddAbsLo12Nc,
];

impl Code {
    /// The addresses, as `function` names them.
    pub fn relocs(&self, function: &Function, id: FuncId) -> Vec<ModuleReloc> {
        let names = function.params.user_named_funcs();
        let name = |to: &To| match *to {
            To::Name(n) => {
                let name = &names[UserExternalNameRef::from_u32(n)];
                ModuleRelocTarget::user(name.namespace, name.index)
            }
            To::Library(call) => ModuleRelocTarget::LibCall(call),
            To::Known(symbol) => ModuleRelocTarget::KnownSymbol(symbol),
            To::Here(offset) => ModuleRelocTarget::FunctionOffset(id, offset),
        };
        self.addresses.iter().map(|a| ModuleReloc { offset: a.offset, kind: a.kind, name: name(&a.to), addend: a.addend }).collect()
    }
}

fn compile(isa: &dyn TargetIsa, context: &mut Context) -> Result<Code, String> {
    context.compile(isa, &mut ControlPlane::default()).map_err(|e| format!("{:?}", e.inner))?;
    let compiled = context.compiled_code().expect("just compiled");
    let addresses = compiled.buffer.relocs().iter().map(|reloc| {
        let to = match &reloc.target {
            RelocTarget::ExternalName(ExternalName::User(name)) => To::Name(name.as_u32()),
            RelocTarget::ExternalName(ExternalName::LibCall(call)) => To::Library(*call),
            RelocTarget::ExternalName(ExternalName::KnownSymbol(symbol)) => To::Known(*symbol),
            RelocTarget::ExternalName(ExternalName::TestCase(_)) => unreachable!("only Cranelift's own tests"),
            RelocTarget::Label(label) => To::Here(label.as_offset()),
        };
        Address { offset: reloc.offset, kind: reloc.kind, to, addend: reloc.addend }
    });
    Ok(Code {
        alignment: compiled.buffer.min_alignment as u64,
        bytes: compiled.buffer.data().to_vec(),
        addresses: addresses.collect(),
    })
}

/// What tells one function's code from another's: everything Cranelift is given,
/// except the names, which are filled in afterwards.
pub type Key = (u64, u64);

fn key(function: &Function) -> Key {
    let pass = |first: u8| {
        let mut hasher = DefaultHasher::new();
        first.hash(&mut hasher);
        function.stencil.hash(&mut hasher);
        hasher.finish()
    };
    (pass(0), pass(1))
}

pub struct Made {
    pub key: Key,
    pub code: Code,
    pub reused: bool,
}

/// How many functions to work on at once.
fn jobs() -> usize {
    let asked = std::env::var("RITSU_JOBS").ok().and_then(|n| n.parse().ok()).filter(|&n| n > 0);
    asked.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get())).min(64)
}

/// The code of each function, in the order given: what was kept if it is there,
/// and otherwise made now, on as many threads as the computer has.
pub fn compile_all(isa: &dyn TargetIsa, cache: &Cache, contexts: Vec<&mut Context>) -> Vec<Result<Made, String>> {
    let one = |context: &mut Context| {
        // With nowhere to keep it, there is nothing to tell apart.
        let key = if cache.file.is_some() { key(&context.func) } else { (0, 0) };
        if let Some(code) = cache.get(key, context.func.params.user_named_funcs().len()) {
            return Ok(Made { key, code: code.clone(), reused: true });
        }
        Ok(Made { key, code: compile(isa, context)?, reused: false })
    };
    let count = contexts.len();
    let waiting = Mutex::new(contexts.into_iter().enumerate());
    let done: Mutex<Vec<Option<Result<Made, String>>>> = Mutex::new((0..count).map(|_| None).collect());
    let work = || loop {
        let next = waiting.lock().unwrap().next();
        let Some((at, context)) = next else { break };
        let made = one(context);
        done.lock().unwrap()[at] = Some(made);
    };
    std::thread::scope(|scope| {
        for _ in 1..jobs().min(count) {
            // The compiler runs with a large stack, so its helpers get one too.
            // If one cannot start, the others do its share.
            let _ = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, &work);
        }
        work();
    });
    let done = done.into_inner().unwrap();
    done.into_iter().map(|made| made.expect("every function was taken")).collect()
}

/// The code kept from the last build of one program.
pub struct Cache {
    /// Where it is kept, if anywhere.
    file: Option<PathBuf>,
    /// Which ritsu made it: code from another one is not used.
    stamp: u64,
    kept: HashMap<Key, Code>,
}

const MAGIC: &[u8] = b"ritsu-c1";

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Where to keep code: RITSU_CACHE ("off" for nowhere), or the usual place for it.
fn folder() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(chosen) = var("RITSU_CACHE") {
        return (chosen != Path::new("off")).then_some(chosen);
    }
    if cfg!(windows) {
        var("LOCALAPPDATA").map(|d| d.join("ritsu").join("cache"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|d| d.join("Library/Caches/ritsu"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|d| d.join(".cache"))).map(|d| d.join("ritsu"))
    }
}

impl Cache {
    /// What is kept for building `source` this way.
    pub fn open(source: &Path, triple: &str, testing: bool) -> Cache {
        let stamp = std::env::current_exe().and_then(std::fs::metadata).and_then(|m| Ok((m.len(), m.modified()?)));
        let source = std::fs::canonicalize(source);
        let (Some(folder), Ok(stamp), Ok(source)) = (folder(), stamp, source) else {
            return Cache { file: None, stamp: 0, kept: HashMap::new() };
        };
        let file = folder.join(format!("{:016x}.code", hash((source, triple, testing))));
        let stamp = hash(stamp);
        let kept = std::fs::read(&file).ok().and_then(|bytes| read(&bytes, stamp)).unwrap_or_default();
        Cache { file: Some(file), stamp, kept }
    }

    fn get(&self, key: Key, names: usize) -> Option<&Code> {
        let code = self.kept.get(&key)?;
        let fits = code.addresses.iter().all(|a| !matches!(a.to, To::Name(n) if n as usize >= names));
        fits.then_some(code)
    }

    /// Keep what the program is made of now, and nothing else.
    pub fn save(&self, made: &[Made]) {
        let Some(file) = &self.file else { return };
        let now: HashMap<Key, &Code> = made.iter().map(|m| (m.key, &m.code)).collect();
        if now.len() == self.kept.len() && now.keys().all(|key| self.kept.contains_key(key)) {
            return;
        }
        let bytes = write(&now, self.stamp);
        // Written beside it and then moved, so no build reads half a file.
        let new = file.with_extension(format!("{}.new", std::process::id()));
        let written = file.parent().is_some_and(|folder| std::fs::create_dir_all(folder).is_ok())
            && std::fs::write(&new, bytes).is_ok()
            && std::fs::rename(&new, file).is_ok();
        if !written {
            let _ = std::fs::remove_file(new);
        }
    }
}

/// The file: what it is, which ritsu wrote it, a sum of the rest, and the rest.
fn write(code: &HashMap<Key, &Code>, stamp: u64) -> Vec<u8> {
    let mut body = Vec::new();
    let number = |body: &mut Vec<u8>, n: u64| body.extend_from_slice(&n.to_le_bytes());
    for (key, code) in code {
        let addresses: Option<Vec<_>> = code
            .addresses
            .iter()
            .map(|a| {
                let kind = KINDS.iter().position(|k| *k == a.kind)?;
                let (tag, value) = match a.to {
                    To::Name(n) => (0, n),
                    To::Library(call) => (1, LibCall::all_libcalls().iter().position(|c| *c == call)? as u32),
                    To::Here(offset) => (2, offset),
                    To::Known(_) => return None,
                };
                Some([u64::from(a.offset), kind as u64, tag, u64::from(value), a.addend as u64])
            })
            .collect();
        let Some(addresses) = addresses else { continue };
        for n in [key.0, key.1, code.alignment, code.bytes.len() as u64, addresses.len() as u64] {
            number(&mut body, n);
        }
        body.extend_from_slice(&code.bytes);
        for n in addresses.into_iter().flatten() {
            number(&mut body, n);
        }
    }
    let mut file = MAGIC.to_vec();
    file.extend_from_slice(&stamp.to_le_bytes());
    file.extend_from_slice(&hash(&body).to_le_bytes());
    file.extend(body);
    file
}

/// Takes the first `n` bytes off what is left.
fn take<'a>(left: &mut &'a [u8], n: u64) -> Option<&'a [u8]> {
    let (first, rest) = left.split_at_checked(usize::try_from(n).ok()?)?;
    *left = rest;
    Some(first)
}

fn number(left: &mut &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(take(left, 8)?.try_into().ok()?))
}

/// What `write` wrote, or nothing if this is not all of it, unchanged.
fn read(mut left: &[u8], stamp: u64) -> Option<HashMap<Key, Code>> {
    let left = &mut left;
    if take(left, MAGIC.len() as u64)? != MAGIC || number(left)? != stamp || number(left)? != hash(left.to_vec()) {
        return None;
    }
    let mut kept = HashMap::new();
    while !left.is_empty() {
        let key = (number(left)?, number(left)?);
        let alignment = number(left)?;
        let (length, count) = (number(left)?, number(left)?);
        let bytes = take(left, length)?.to_vec();
        let mut addresses = Vec::new();
        for _ in 0..count {
            let offset = u32::try_from(number(left)?).ok()?;
            let kind = *KINDS.get(usize::try_from(number(left)?).ok()?)?;
            let (tag, value) = (number(left)?, u32::try_from(number(left)?).ok()?);
            let to = match tag {
                0 => To::Name(value),
                1 => To::Library(*LibCall::all_libcalls().get(value as usize)?),
                2 => To::Here(value),
                _ => return None,
            };
            addresses.push(Address { offset, kind, to, addend: number(left)? as i64 });
        }
        kept.insert(key, Code { alignment, bytes, addresses });
    }
    Some(kept)
}
