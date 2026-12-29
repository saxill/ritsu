//! Text, lists and records: how they are laid out, copied, freed, compared and printed.
//!
//! Every value fits in one 64-bit word. Text, lists and records are pointers.
//! The compiler passes a `Kind`, made at build time, that says what a word is.

use std::alloc::{Layout, alloc, dealloc, realloc};
use std::cmp::Ordering;
use std::mem::ManuallyDrop;

use crate::fail;

/// Pieces of memory handed out and given back, for finding leaks.
pub static mut MADE: u64 = 0;
pub static mut FREED: u64 = 0;

#[repr(C)]
pub struct Str {
    len: usize,
    /// Room for bytes after this header. 0 means the text is part of the
    /// program itself and is never freed or changed.
    room: usize,
}

const HEADER: usize = size_of::<Str>();

#[repr(C)]
pub struct List {
    len: usize,
    data: *mut u64,
    room: usize,
}

#[repr(C)]
pub struct Kind {
    /// 0 int, 1 float, 2 bool, 3 str, 4 list, 5 record
    pub tag: u64,
    /// A list's item kind, or a record's name.
    first: *const u8,
    /// How many fields a record has. (name, kind) pairs follow.
    pub fields: usize,
}

impl Kind {
    fn on_heap(&self) -> bool {
        self.tag >= 3
    }

    pub unsafe fn item(&self) -> &Kind {
        unsafe { &*self.first.cast() }
    }

    pub unsafe fn field(&self, index: usize) -> (&str, &Kind) {
        unsafe {
            let pairs = (&raw const *self).add(1).cast::<*const u8>();
            (text((*pairs.add(index * 2)).cast()), &*(*pairs.add(index * 2 + 1)).cast())
        }
    }
}

// ---- text

fn layout(room: usize) -> Layout {
    Layout::from_size_align(HEADER + room, 8).unwrap()
}

pub unsafe fn text<'a>(at: *const Str) -> &'a str {
    unsafe {
        let bytes = std::slice::from_raw_parts(at.cast::<u8>().add(HEADER), (*at).len);
        std::str::from_utf8_unchecked(bytes)
    }
}

fn with_room(room: usize) -> *mut Str {
    let room = room.max(16);
    unsafe {
        MADE += 1;
        let at = alloc(layout(room)).cast::<Str>();
        if at.is_null() {
            fail_memory();
        }
        at.write(Str { len: 0, room });
        at
    }
}

fn fail_memory() -> ! {
    eprintln!("the program ran out of memory");
    std::process::exit(1);
}

unsafe fn push(at: *mut Str, more: &str) {
    unsafe {
        let end = at.cast::<u8>().add(HEADER + (*at).len);
        std::ptr::copy_nonoverlapping(more.as_ptr(), end, more.len());
        (*at).len += more.len();
    }
}

pub fn new_text(from: &str) -> *mut Str {
    let at = with_room(from.len());
    unsafe { push(at, from) };
    at
}

/// Join two texts. If the first is owned it is used up, growing in place.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_join(a: *mut Str, b: *const Str, owned: u8) -> *mut Str {
    unsafe {
        let more = text(b);
        let need = (*a).len + more.len();
        if owned == 0 || (*a).room == 0 {
            let at = with_room(need);
            push(at, text(a));
            push(at, more);
            return at;
        }
        let mut at = a;
        if need > (*a).room {
            let room = need.max((*a).room * 2);
            at = realloc(a.cast(), layout((*a).room), HEADER + room).cast();
            if at.is_null() {
                fail_memory();
            }
            (*at).room = room;
        }
        push(at, more);
        at
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_cmp(a: *const Str, b: *const Str) -> i64 {
    unsafe { text(a).cmp(text(b)) as i64 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_eq(a: *const Str, b: *const Str) -> u8 {
    u8::from(unsafe { text(a) == text(b) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_len(a: *const Str) -> i64 {
    unsafe { text(a).chars().count() as i64 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_at(a: *const Str, index: i64, line: i64) -> *mut Str {
    let text = unsafe { text(a) };
    let from_end = index < 0;
    let found = if from_end {
        text.chars().rev().nth(index.unsigned_abs() as usize - 1)
    } else {
        text.chars().nth(index as usize)
    };
    match found {
        Some(letter) => new_text(letter.encode_utf8(&mut [0; 4])),
        None => fail(line, &format!("position {index} is outside a text of {}", text.chars().count())),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_chars(a: *const Str) -> *mut List {
    list_of(unsafe { text(a) }.chars().map(|c| new_text(c.encode_utf8(&mut [0; 4])) as u64).collect())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_upper(a: *const Str) -> *mut Str {
    new_text(&unsafe { text(a) }.to_uppercase())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_lower(a: *const Str) -> *mut Str {
    new_text(&unsafe { text(a) }.to_lowercase())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_trim(a: *const Str) -> *mut Str {
    new_text(unsafe { text(a) }.trim())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_split(a: *const Str, by: *const Str, line: i64) -> *mut List {
    let (a, by) = unsafe { (text(a), text(by)) };
    if by.is_empty() {
        fail(line, "text can't be split by empty text");
    }
    list_of(a.split(by).map(|part| new_text(part) as u64).collect())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_replace(a: *const Str, from: *const Str, to: *const Str) -> *mut Str {
    unsafe { new_text(&text(a).replace(text(from), text(to))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_starts_with(a: *const Str, part: *const Str) -> u8 {
    u8::from(unsafe { text(a).starts_with(text(part)) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_ends_with(a: *const Str, part: *const Str) -> u8 {
    u8::from(unsafe { text(a).ends_with(text(part)) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_contains(part: *const Str, a: *const Str) -> u8 {
    u8::from(unsafe { text(a).contains(text(part)) })
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_int_to_str(value: i64) -> *mut Str {
    new_text(&value.to_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_float_to_str(value: f64) -> *mut Str {
    new_text(&format!("{value:?}"))
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_bool_to_str(value: u8) -> *mut Str {
    new_text(if value != 0 { "True" } else { "False" })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_to_int(a: *const Str, line: i64) -> i64 {
    let text = unsafe { text(a) };
    text.trim().parse().unwrap_or_else(|_| fail(line, &format!("{text:?} is not an int")))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_to_float(a: *const Str, line: i64) -> f64 {
    let text = unsafe { text(a) };
    text.trim().parse().unwrap_or_else(|_| fail(line, &format!("{text:?} is not a float")))
}

// ---- lists and records

pub fn list_of(items: Vec<u64>) -> *mut List {
    let mut items = ManuallyDrop::new(items);
    unsafe { MADE += 1 };
    Box::into_raw(Box::new(List { len: items.len(), data: items.as_mut_ptr(), room: items.capacity() }))
}

/// Use the list's items as a Vec, then put them back.
unsafe fn with_items<R>(list: *mut List, work: impl FnOnce(&mut Vec<u64>) -> R) -> R {
    unsafe {
        let mut items = ManuallyDrop::new(Vec::from_raw_parts((*list).data, (*list).len, (*list).room));
        let result = work(&mut items);
        list.write(List { len: items.len(), data: items.as_mut_ptr(), room: items.capacity() });
        result
    }
}

pub unsafe fn items<'a>(list: *const List) -> &'a [u64] {
    unsafe { std::slice::from_raw_parts((*list).data, (*list).len) }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_list_new(room: i64) -> *mut List {
    list_of(Vec::with_capacity(room as usize))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_add(list: *mut List, item: u64) {
    unsafe { with_items(list, |items| items.push(item)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_pop(list: *mut List, line: i64) -> u64 {
    unsafe { with_items(list, Vec::pop) }.unwrap_or_else(|| fail(line, "the list is empty"))
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_fail_position(line: i64, index: i64, len: i64) -> ! {
    fail(line, &format!("position {index} is outside a list of {len}"))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_join(list: *const List, by: *const Str) -> *mut Str {
    unsafe {
        let (items, by) = (items(list), text(by));
        let total: usize = items.iter().map(|i| text(*i as *const Str).len() + by.len()).sum();
        let at = with_room(total);
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                push(at, by);
            }
            push(at, text(*item as *const Str));
        }
        at
    }
}

unsafe fn order(a: u64, b: u64, kind: &Kind) -> Ordering {
    match kind.tag {
        0 | 2 => (a as i64).cmp(&(b as i64)),
        1 => f64::from_bits(a).total_cmp(&f64::from_bits(b)),
        _ => unsafe { text(a as *const Str).cmp(text(b as *const Str)) },
    }
}

/// What to compare items by: a field if `field` is not negative, or the item itself.
unsafe fn key(item: u64, field: i64) -> u64 {
    if field < 0 { item } else { unsafe { *(item as *const u64).add(field as usize) } }
}

unsafe fn key_kind(item: &Kind, field: i64) -> &Kind {
    if field < 0 { item } else { unsafe { item.field(field as usize).1 } }
}

/// The position of the first largest or smallest item.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_best(list: *const List, item: &Kind, field: i64, max: i64, line: i64) -> i64 {
    unsafe {
        let items = items(list);
        if items.is_empty() {
            fail(line, "the list is empty");
        }
        let kind = key_kind(item, field);
        let wanted = if max != 0 { Ordering::Greater } else { Ordering::Less };
        let mut best = 0;
        for i in 1..items.len() {
            if order(key(items[i], field), key(items[best], field), kind) == wanted {
                best = i;
            }
        }
        best as i64
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_sort(list: *mut List, item: &Kind, field: i64) {
    unsafe {
        let kind = key_kind(item, field);
        with_items(list, |items| items.sort_by(|a, b| order(key(*a, field), key(*b, field), kind)));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_reverse(list: *mut List) {
    unsafe { with_items(list, |items| items.reverse()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_contains(list: *const List, item: u64, kind: &Kind) -> u8 {
    unsafe { u8::from(items(list).iter().any(|i| same(*i, item, kind))) }
}

fn record_layout(fields: usize) -> Layout {
    // At least one word, because an empty record still needs an address.
    Layout::array::<u64>(fields.max(1)).unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_record_new(fields: i64) -> *mut u64 {
    unsafe {
        MADE += 1;
        let at = alloc(record_layout(fields as usize)).cast::<u64>();
        if at.is_null() {
            fail_memory();
        }
        at
    }
}

// ---- any kind of value

unsafe fn copy(word: u64, kind: &Kind) -> u64 {
    unsafe {
        match kind.tag {
            3 => {
                let at = word as *const Str;
                if (*at).room == 0 { word } else { new_text(text(at)) as u64 }
            }
            4 => {
                let (items, item) = (items(word as *const List), kind.item());
                let copied = if item.on_heap() { items.iter().map(|i| copy(*i, item)).collect() } else { items.to_vec() };
                list_of(copied) as u64
            }
            5 => {
                let (from, to) = (word as *const u64, rt_record_new(kind.fields as i64));
                for i in 0..kind.fields {
                    to.add(i).write(copy(*from.add(i), kind.field(i).1));
                }
                to as u64
            }
            _ => word,
        }
    }
}

pub unsafe fn free(word: u64, kind: &Kind) {
    unsafe {
        match kind.tag {
            3 => {
                let at = word as *mut Str;
                if (*at).room != 0 {
                    FREED += 1;
                    dealloc(at.cast(), layout((*at).room));
                }
            }
            4 => {
                let list = Box::from_raw(word as *mut List);
                let items = Vec::from_raw_parts(list.data, list.len, list.room);
                let item = kind.item();
                if item.on_heap() {
                    items.iter().for_each(|i| free(*i, item));
                }
                FREED += 1;
            }
            5 => {
                let at = word as *mut u64;
                for i in 0..kind.fields {
                    free(*at.add(i), kind.field(i).1);
                }
                FREED += 1;
                dealloc(at.cast(), record_layout(kind.fields));
            }
            _ => {}
        }
    }
}

unsafe fn same(a: u64, b: u64, kind: &Kind) -> bool {
    unsafe {
        match kind.tag {
            1 => f64::from_bits(a) == f64::from_bits(b),
            3 => text(a as *const Str) == text(b as *const Str),
            4 => {
                let (a, b) = (items(a as *const List), items(b as *const List));
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(*a, *b, kind.item()))
            }
            5 => (0..kind.fields).all(|i| same(*(a as *const u64).add(i), *(b as *const u64).add(i), kind.field(i).1)),
            _ => a == b,
        }
    }
}

unsafe fn show(word: u64, kind: &Kind, out: &mut String) {
    use std::fmt::Write;
    unsafe {
        let _ = match kind.tag {
            0 => write!(out, "{}", word as i64),
            1 => write!(out, "{:?}", f64::from_bits(word)),
            2 => write!(out, "{}", if word != 0 { "True" } else { "False" }),
            3 => write!(out, "{:?}", text(word as *const Str)),
            4 => {
                out.push('[');
                for (i, item) in items(word as *const List).iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    show(*item, kind.item(), out);
                }
                write!(out, "]")
            }
            _ => {
                let _ = write!(out, "{}(", text(kind.first.cast()));
                for i in 0..kind.fields {
                    let (name, field) = kind.field(i);
                    let _ = write!(out, "{}{name}=", if i > 0 { ", " } else { "" });
                    show(*(word as *const u64).add(i), field, out);
                }
                write!(out, ")")
            }
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_copy(word: u64, kind: &Kind) -> u64 {
    unsafe { copy(word, kind) }
}

/// Free a value. 0 means it was handed over to someone else.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_free(word: u64, kind: &Kind) {
    if word != 0 {
        unsafe { free(word, kind) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_same(a: u64, b: u64, kind: &Kind) -> u8 {
    u8::from(unsafe { same(a, b, kind) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_print_value(word: u64, kind: &Kind) {
    let mut out = String::new();
    unsafe { show(word, kind, &mut out) };
    print!("{out}");
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_print_str(at: *const Str) {
    print!("{}", unsafe { text(at) });
}

/// Called when the program ends normally. RITSU_MEMORY=1 reports what was used.
#[unsafe(no_mangle)]
pub extern "C" fn rt_finish() {
    if std::env::var_os("RITSU_MEMORY").is_some() {
        let (made, freed) = unsafe { (MADE, FREED) };
        eprintln!("memory: {made} made, {freed} freed");
    }
}
