//! Text, lists and records: how they are laid out, copied, freed, compared and printed.
//!
//! Every value fits in one 64-bit word. Text, lists and records are pointers.
//! The compiler passes a `Kind`, made at build time, that says what a word is.

use std::cmp::Ordering;
use std::mem::ManuallyDrop;

use crate::dict::{self, Dict};
use crate::fail;
use crate::pool::{self, What, give, take};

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
    /// 0 int, 1 float, 2 bool, 3 str, 4 list, 5 record, 6 dict
    pub tag: u64,
    /// The kind of what a list or dict holds, or a record's name.
    first: *const u8,
    /// How many fields a record has. For each one follow its name, its kind,
    /// and what it is if it is left out, as JSON, or null.
    /// For a dict, this is the tag of its keys.
    pub fields: usize,
}

// Never changed once the program is built.
unsafe impl Sync for Kind {}

impl Kind {
    pub const fn plain(tag: u64) -> Kind {
        Kind { tag, first: std::ptr::null(), fields: 0 }
    }

    pub fn on_heap(&self) -> bool {
        self.tag >= 3
    }

    pub unsafe fn item(&self) -> &Kind {
        unsafe { &*self.first.cast() }
    }

    #[inline]
    pub unsafe fn field_kind(&self, index: usize) -> &Kind {
        unsafe { &*(*(&raw const *self).add(1).cast::<*const u8>().add(index * 3 + 1)).cast() }
    }

    pub unsafe fn field(&self, index: usize) -> (&str, &Kind) {
        unsafe {
            let pairs = (&raw const *self).add(1).cast::<*const u8>();
            (text((*pairs.add(index * 3)).cast()), &*(*pairs.add(index * 3 + 1)).cast())
        }
    }

    /// What a field is if it is left out, as JSON.
    pub unsafe fn default(&self, index: usize) -> Option<&str> {
        unsafe {
            let default = *(&raw const *self).add(1).cast::<*const Str>().add(index * 3 + 2);
            (!default.is_null()).then(|| text(default))
        }
    }
}

// ---- text

pub unsafe fn text<'a>(at: *const Str) -> &'a str {
    unsafe {
        let bytes = std::slice::from_raw_parts(at.cast::<u8>().add(HEADER), (*at).len);
        std::str::from_utf8_unchecked(bytes)
    }
}

pub fn with_room(room: usize) -> *mut Str {
    let room = room.max(16);
    unsafe {
        let at = take(HEADER + room, What::Plain).cast::<Str>();
        at.write(Str { len: 0, room });
        at
    }
}

/// Copy text. Most pieces are short, and for those two overlapping steps are
/// quicker than calling the system's copy.
#[inline]
unsafe fn copy_bytes(from: *const u8, to: *mut u8, size: usize) {
    unsafe fn both_ends<T>(from: *const u8, to: *mut u8, size: usize) {
        unsafe {
            let last = size - size_of::<T>();
            let (a, b) = (from.cast::<T>().read_unaligned(), from.add(last).cast::<T>().read_unaligned());
            to.cast::<T>().write_unaligned(a);
            to.add(last).cast::<T>().write_unaligned(b);
        }
    }
    unsafe {
        match size {
            0 => {}
            1 => *to = *from,
            2..4 => both_ends::<u16>(from, to, size),
            4..8 => both_ends::<u32>(from, to, size),
            8..=16 => both_ends::<u64>(from, to, size),
            _ => std::ptr::copy_nonoverlapping(from, to, size),
        }
    }
}

unsafe fn push(at: *mut Str, more: &str) {
    unsafe {
        let end = at.cast::<u8>().add(HEADER + (*at).len);
        copy_bytes(more.as_ptr(), end, more.len());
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
    unsafe { join(a, text(b), owned != 0) }
}

#[inline]
pub unsafe fn join(a: *mut Str, more: &str, owned: bool) -> *mut Str {
    unsafe {
        let need = (*a).len + more.len();
        // Text that is part of the program has no room, and must not even be touched.
        if owned && need <= (*a).room && (*a).room != 0 {
            push(a, more);
            return a;
        }
        let grows = owned && (*a).room != 0;
        let at = with_room(if grows { need.max((*a).room * 2) } else { need });
        push(at, text(a));
        push(at, more);
        if grows {
            free_text(a);
        }
        at
    }
}

unsafe fn free_text(at: *mut Str) {
    unsafe { give(at.cast(), HEADER + (*at).room) }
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
        None => fail(line, format!("position {index} is outside a text of {}", text.chars().count())),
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

/// Text for a person to look at: letters that can't be seen, or that change
/// how others look, are shown as their number, like <27>.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_visible(a: *const Str) -> *mut Str {
    new_text(&visible(unsafe { text(a) }))
}

pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = ' ';
    for c in text.chars() {
        // Some languages and emoji put these between two letters.
        let joins = matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0f}') && !before.is_ascii() && !is_hidden(before);
        if is_hidden(c) && !joins {
            out.push_str(&format!("<{}>", u32::from(c)));
        } else {
            out.push(c);
        }
        before = c;
    }
    out
}

fn is_hidden(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\t')
        || matches!(u32::from(c), 0xad | 0x34f | 0x61c | 0x115f | 0x1160 | 0x17b4 | 0x17b5 | 0x180b..=0x180f | 0x200b..=0x200f
            | 0x2028..=0x202e | 0x2060..=0x206f | 0x2800 | 0x3164 | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xfffb | 0x1d173..=0x1d17a
            | 0xe0000..=0xe0fff)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_split(a: *const Str, by: *const Str, line: i64) -> *mut List {
    let (a, by) = unsafe { (text(a), text(by)) };
    if by.is_empty() {
        fail(line, "text can't be split by empty text");
    }
    list_of(a.split(by).map(|part| new_text(part) as u64).collect())
}

/// split() without a text to split by: the words, whatever is between them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_words(a: *const Str) -> *mut List {
    list_of(unsafe { text(a) }.split_whitespace().map(|word| new_text(word) as u64).collect())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_lines(a: *const Str) -> *mut List {
    list_of(unsafe { text(a) }.lines().map(|line| new_text(line) as u64).collect())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_reverse(a: *const Str) -> *mut Str {
    new_text(&unsafe { text(a) }.chars().rev().collect::<String>())
}

/// Whether there is something, and all of it is like this.
fn all_letters(text: &str, is: fn(char) -> bool) -> u8 {
    u8::from(!text.is_empty() && text.chars().all(is))
}

/// Only 0 to 9, which are the digits that can be turned into an int.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_is_digit(a: *const Str) -> u8 {
    all_letters(unsafe { text(a) }, |c| c.is_ascii_digit())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_is_letter(a: *const Str) -> u8 {
    all_letters(unsafe { text(a) }, char::is_alphabetic)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_is_space(a: *const Str) -> u8 {
    all_letters(unsafe { text(a) }, char::is_whitespace)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_ord(a: *const Str, line: i64) -> i64 {
    let mut letters = unsafe { text(a) }.chars();
    match (letters.next(), letters.next()) {
        (Some(letter), None) => i64::from(u32::from(letter)),
        _ => fail(line, format!("\"ord\" needs one letter, not a text of {}", unsafe { rt_str_len(a) })),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_chr(number: i64, line: i64) -> *mut Str {
    match u32::try_from(number).ok().and_then(char::from_u32) {
        Some(letter) => new_text(letter.encode_utf8(&mut [0; 4])),
        None => fail(line, format!("there is no letter with the number {number}")),
    }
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

/// The position of a letter, given how many bytes come before it.
fn letters(text: &str, bytes: usize) -> i64 {
    text[..bytes].chars().count() as i64
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_find(a: *const Str, part: *const Str) -> i64 {
    unsafe { text(a).find(text(part)).map_or(-1, |at| letters(text(a), at)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_count(a: *const Str, part: *const Str) -> i64 {
    unsafe { text(a).matches(text(part)).count() as i64 }
}

/// The start and end of a part, for something of this length. As in Python,
/// negative ones count from the end, and what is outside is left out.
fn bounds(from: i64, to: i64, len: usize) -> (usize, usize) {
    let inside = |at: i64| (if at < 0 { at.saturating_add(len as i64) } else { at }).clamp(0, len as i64) as usize;
    let (from, to) = (inside(from), inside(to));
    (from, to.max(from))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_part(a: *const Str, from: i64, to: i64) -> *mut Str {
    let text = unsafe { text(a) };
    if text.is_ascii() {
        let (from, to) = bounds(from, to, text.len());
        return new_text(&text[from..to]);
    }
    let (from, to) = bounds(from, to, text.chars().count());
    let mut starts = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    let start = starts.nth(from).unwrap_or(text.len());
    let end = if to > from { starts.nth(to - from - 1).unwrap_or(text.len()) } else { start };
    new_text(&text[start..end])
}

/// How many times something of this size is repeated. Stops the program if
/// that can't possibly fit in memory.
fn times(n: i64, size: usize, line: i64) -> usize {
    let n = n.max(0) as usize;
    if size.checked_mul(n).is_none_or(|total| total > 1 << 46) {
        fail(line, "the result is too big");
    }
    n
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_repeat(a: *const Str, n: i64, line: i64) -> *mut Str {
    let text = unsafe { text(a) };
    let n = times(n, text.len(), line);
    let at = with_room(text.len() * n);
    (0..n).for_each(|_| unsafe { push(at, text) });
    at
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_int_to_str(value: i64) -> *mut Str {
    new_text(digits(value, &mut [0; 20]))
}

/// A whole number as text, which is faster than `format!`.
pub fn digits(value: i64, digits: &mut [u8; 20]) -> &str {
    let mut at = digits.len();
    let mut rest = value.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if value < 0 {
        at -= 1;
        digits[at] = b'-';
    }
    unsafe { std::str::from_utf8_unchecked(&digits[at..]) }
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
    text.trim().parse().unwrap_or_else(|_| fail(line, format!("{text:?} is not an int")))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_str_to_float(a: *const Str, line: i64) -> f64 {
    let text = unsafe { text(a) };
    text.trim().parse().unwrap_or_else(|_| fail(line, format!("{text:?} is not a float")))
}

// ---- lists and records

pub fn list_of(items: Vec<u64>) -> *mut List {
    let mut items = ManuallyDrop::new(items);
    let list = take(size_of::<List>(), What::List).cast::<List>();
    unsafe { list.write(List { len: items.len(), data: items.as_mut_ptr(), room: items.capacity() }) };
    list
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

/// A list that looks at a part of another one. It must never be changed or freed.
pub fn view(list: &List, from: usize, to: usize) -> List {
    List { len: to - from, data: list.data.wrapping_add(from), room: 0 }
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

/// Take out what is at a position.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_take(list: *mut List, index: i64, line: i64) -> u64 {
    unsafe {
        let len = (*list).len;
        let at = if index < 0 { index + len as i64 } else { index };
        if at < 0 || at >= len as i64 {
            rt_fail_position(line, index, len as i64);
        }
        with_items(list, |items| items.remove(at as usize))
    }
}

/// As in Python, a position outside the list means its start or end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_insert(list: *mut List, index: i64, item: u64) {
    unsafe {
        let at = bounds(index, i64::MAX, (*list).len).0;
        with_items(list, |items| items.insert(at, item));
    }
}

/// Put what another list holds at the end of this one. Both can be the same list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_extend(list: *mut List, more: *mut List, item: &Kind, used_up: u8) {
    unsafe {
        if used_up != 0 {
            with_items(more, |more| with_items(list, |items| items.append(more)));
            free_list(more);
        } else {
            let copied = copy_items(more, item);
            with_items(list, |items| items.extend(copied));
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_part(list: *const List, from: i64, to: i64, item: &Kind) -> *mut List {
    unsafe {
        let (from, to) = bounds(from, to, (*list).len);
        list_of(items(list)[from..to].iter().map(|i| copy(*i, item)).collect())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_repeat(list: *const List, n: i64, item: &Kind, line: i64) -> *mut List {
    unsafe {
        let n = times(n, (*list).len * 8, line);
        let mut all = Vec::with_capacity((*list).len * n);
        (0..n).for_each(|_| all.extend(copy_items(list, item)));
        list_of(all)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_find(list: *const List, item: u64, kind: &Kind) -> i64 {
    unsafe { items(list).iter().position(|i| same(*i, item, kind)).map_or(-1, |at| at as i64) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_count(list: *const List, item: u64, kind: &Kind) -> i64 {
    unsafe { items(list).iter().filter(|i| same(**i, item, kind)).count() as i64 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_pick(list: *const List, line: i64) -> i64 {
    match unsafe { (*list).len } {
        0 => fail(line, "the list is empty"),
        len => crate::numbers::below(len as u64) as i64,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_list_shuffle(list: *mut List) {
    unsafe {
        with_items(list, |items| {
            for i in (1..items.len()).rev() {
                items.swap(i, crate::numbers::below(i as u64 + 1) as usize);
            }
        });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_fail_position(line: i64, index: i64, len: i64) -> ! {
    fail(line, format!("position {index} is outside a list of {len}"))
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
        with_items(list, |items| {
            if kind.tag == 3 {
                items.sort_by(|a, b| order(key(*a, field), key(*b, field), kind));
                return;
            }
            // Fetch each number once, instead of at every comparison. The bits
            // of floats can be compared as ints once negative ones are turned round.
            let number = |word: u64| if kind.tag == 1 { (word as i64) ^ (((word as i64) >> 63) as u64 >> 1) as i64 } else { word as i64 };
            let mut keyed: Vec<(i64, u64)> = items.iter().map(|i| (number(key(*i, field)), *i)).collect();
            keyed.sort_by_key(|(number, _)| *number);
            for (item, (_, sorted)) in items.iter_mut().zip(keyed) {
                *item = sorted;
            }
        });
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

fn record_size(fields: usize) -> usize {
    // At least one word, because an empty record still needs an address.
    fields.max(1) * size_of::<u64>()
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_record_new(fields: i64) -> *mut u64 {
    take(record_size(fields as usize), What::Plain).cast()
}

// ---- any kind of value

unsafe fn copy_items(list: *const List, item: &Kind) -> Vec<u64> {
    unsafe {
        let items = items(list);
        if item.on_heap() { items.iter().map(|i| copy(*i, item)).collect() } else { items.to_vec() }
    }
}

pub unsafe fn copy(word: u64, kind: &Kind) -> u64 {
    unsafe {
        match kind.tag {
            3 => {
                let at = word as *const Str;
                if (*at).room == 0 { word } else { new_text(text(at)) as u64 }
            }
            4 => list_of(copy_items(word as *const List, kind.item())) as u64,
            6 => dict::copied(&*(word as *const Dict), kind) as u64,
            5 => {
                let (from, to) = (word as *const u64, rt_record_new(kind.fields as i64));
                for i in 0..kind.fields {
                    to.add(i).write(copy(*from.add(i), kind.field_kind(i)));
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
            3 => free_str(word as *mut Str),
            4 => {
                let (list, item) = (word as *mut List, kind.item());
                if item.on_heap() {
                    items(list).iter().for_each(|i| free(*i, item));
                }
                free_list(list);
            }
            6 => dict::free_dict(word as *mut Dict, kind),
            5 => {
                let at = word as *mut u64;
                for i in 0..kind.fields {
                    free(*at.add(i), kind.field_kind(i));
                }
                free_record(at, kind.fields);
            }
            _ => {}
        }
    }
}

unsafe fn drop_items(at: *mut List) {
    unsafe {
        let list = at.read();
        drop(Vec::from_raw_parts(list.data, list.len, list.room));
    }
}

/// Free a list, but not what is in it.
unsafe fn free_list(at: *mut List) {
    unsafe {
        drop_items(at);
        give(at.cast(), size_of::<List>());
    }
}

/// Free a text, unless it is part of the program.
pub unsafe fn free_str(at: *mut Str) {
    unsafe {
        if (*at).room != 0 {
            free_text(at);
        }
    }
}

/// Free a record, but not what is in it.
pub unsafe fn free_record(at: *mut u64, fields: usize) {
    unsafe { give(at.cast(), record_size(fields)) }
}

/// Every piece of memory that a value is made of, with its size.
unsafe fn pieces(word: u64, kind: &Kind, found: &mut impl FnMut(*mut u8, usize)) {
    unsafe {
        match kind.tag {
            3 => {
                let at = word as *mut Str;
                if (*at).room != 0 {
                    found(at.cast(), HEADER + (*at).room);
                }
            }
            4 => {
                if kind.item().on_heap() {
                    items(word as *const List).iter().for_each(|i| pieces(*i, kind.item(), found));
                }
                found(word as *mut u8, size_of::<List>());
            }
            5 => {
                (0..kind.fields).for_each(|i| pieces(*(word as *const u64).add(i), kind.field_kind(i), found));
                found(word as *mut u8, record_size(kind.fields));
            }
            6 => {
                for entry in (*(word as *const Dict)).entries() {
                    pieces(entry.key, dict::key_kind(kind), found);
                    pieces(entry.value, kind.item(), found);
                }
                found(word as *mut u8, size_of::<Dict>());
            }
            _ => {}
        }
    }
}

/// Give a value to a "try" that is `up` steps further out, or to none, so that
/// it stays when something fails in here.
pub unsafe fn keep(word: u64, kind: &Kind, ring: *mut pool::Links) {
    unsafe { pieces(word, kind, &mut |at, size| pool::move_to(at, size, ring)) }
}

/// Free everything that was made since a ring was started. The values are not
/// followed: each piece they are made of is in the ring itself.
pub unsafe fn free_ring(ring: *mut pool::Links) {
    unsafe {
        pool::free_ring(ring, |at, what| match what {
            What::Plain => {}
            What::List => drop_items(at.cast()),
            What::Dict => (*at.cast::<Dict>()).drop_entries(),
        });
    }
}

pub unsafe fn same(a: u64, b: u64, kind: &Kind) -> bool {
    unsafe {
        match kind.tag {
            1 => f64::from_bits(a) == f64::from_bits(b),
            3 => text(a as *const Str) == text(b as *const Str),
            4 => {
                let (a, b) = (items(a as *const List), items(b as *const List));
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(*a, *b, kind.item()))
            }
            5 => (0..kind.fields).all(|i| same(*(a as *const u64).add(i), *(b as *const u64).add(i), kind.field_kind(i))),
            6 => dict::are_same(&*(a as *const Dict), &*(b as *const Dict), kind),
            _ => a == b,
        }
    }
}

/// A value as text, the way it is shown inside a list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_show(word: u64, kind: &Kind) -> *mut Str {
    let mut out = String::new();
    unsafe { show(word, kind, &mut out) };
    new_text(&out)
}

pub unsafe fn show(word: u64, kind: &Kind, out: &mut String) {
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
            6 => {
                out.push('{');
                for (i, entry) in (*(word as *const Dict)).entries().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    show(entry.key, dict::key_kind(kind), out);
                    out.push_str(": ");
                    show(entry.value, kind.item(), out);
                }
                write!(out, "}}")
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
    say!("{out}");
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_print_str(at: *const Str) {
    say!("{}", unsafe { text(at) });
}

/// Called when the program ends normally. RITSU_MEMORY=1 reports what was used.
#[unsafe(no_mangle)]
pub extern "C" fn rt_finish() {
    crate::flush();
    if std::env::var_os("RITSU_MEMORY").is_some() {
        let (made, freed) = pool::counts();
        crate::complain(&format!("memory: {made} made, {freed} freed"));
    }
}
