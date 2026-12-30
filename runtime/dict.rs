//! Dicts: a table for finding a key quickly, and the entries in the order they
//! were put in.

use std::mem::ManuallyDrop;

use crate::fail;
use crate::pool::{What, give, take};
use crate::values::{Kind, List, Str, copy, free, list_of, same, text};

/// Must match the offsets in src/codegen.rs.
#[repr(C)]
pub struct Entry {
    /// Made from the key. Never 0, unless the entry was taken out.
    hash: u64,
    pub key: u64,
    pub value: u64,
}

/// Must match the offsets in src/codegen.rs.
#[repr(C)]
pub struct Dict {
    /// How many entries there are, without those that were taken out.
    len: usize,
    entries: *mut Entry,
    /// With those that were taken out.
    used: usize,
    room: usize,
    /// Where each entry is, found by its hash. Twice as many as there is room
    /// for entries, so that at least half is always empty (0). The lower half of
    /// each is the entry's position and 1, the upper half that of its hash.
    table: *mut u64,
}

const UPPER: u64 = 0xffff_ffff_0000_0000;

/// The kind of a dict's keys: 0 is int, 3 is str.
pub fn key_kind(kind: &Kind) -> &'static Kind {
    // Keys only need their tag.
    static INT: Kind = Kind::plain(0);
    static STR: Kind = Kind::plain(3);
    if kind.fields == 3 { &STR } else { &INT }
}

// ---- hashes

/// Another number each time a program runs, so that nobody can choose keys
/// that make a program slow.
static mut SEED: u64 = 0;

pub fn prepare() {
    unsafe { SEED = crate::numbers::unexpected() };
}

#[inline]
fn fold(a: u64, b: u64) -> u64 {
    let both = u128::from(a) * u128::from(b);
    both as u64 ^ (both >> 64) as u64
}

#[inline]
unsafe fn hash(key: u64, kind: &Kind) -> u64 {
    const A: u64 = 0x9e37_79b9_7f4a_7c15;
    const B: u64 = 0xd6e8_feb8_6659_fd93;
    let seed = unsafe { SEED };
    let made = if kind.fields == 0 {
        fold(key ^ seed, A)
    } else {
        let bytes = unsafe { text(key as *const Str) }.as_bytes();
        let mut state = seed ^ (bytes.len() as u64).wrapping_mul(A);
        let mut pieces = bytes.chunks_exact(8);
        for piece in &mut pieces {
            state = fold(state ^ u64::from_le_bytes(piece.try_into().unwrap()), B);
        }
        let mut last = 0;
        for byte in pieces.remainder() {
            last = last << 8 | u64::from(*byte);
        }
        fold(state ^ last, A)
    };
    made | 1 << 63
}

impl Dict {
    /// The entries that were not taken out.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.all().iter().filter(|entry| entry.hash != 0)
    }

    fn all(&self) -> &[Entry] {
        unsafe { std::slice::from_raw_parts(self.entries, self.used) }
    }

    fn mask(&self) -> usize {
        self.room * 2 - 1
    }

    /// The place in the table and the position of the entry with this key.
    #[inline]
    unsafe fn find(&self, key: u64, hash: u64, kind: &Kind) -> Option<(usize, usize)> {
        if self.len == 0 {
            return None;
        }
        let mask = self.mask();
        let mut place = hash as usize & mask;
        loop {
            let found = unsafe { *self.table.add(place) };
            if found == 0 {
                return None;
            }
            if (found ^ hash) & UPPER == 0 {
                let position = (found & !UPPER) as usize - 1;
                let entry = unsafe { &*self.entries.add(position) };
                let same = || unsafe { text(entry.key as *const Str) == text(key as *const Str) };
                if entry.key == key || kind.fields == 3 && entry.hash == hash && same() {
                    return Some((place, position));
                }
            }
            place = (place + 1) & mask;
        }
    }

    /// Give it room for this many entries, leaving out those that were taken out.
    fn set_room(&mut self, room: usize) {
        let room = room.max(4).next_power_of_two();
        if room > 1 << 31 {
            eprintln!("the program ran out of memory");
            std::process::exit(1);
        }
        let mut old = unsafe { Vec::from_raw_parts(self.entries, self.used, self.room) };
        old.retain(|entry| entry.hash != 0);
        old.reserve_exact(room - old.len());
        old.shrink_to(room);
        let table = if room == self.room {
            let mut table = unsafe { Vec::from_raw_parts(self.table, room * 2, room * 2) };
            table.fill(0);
            table
        } else {
            self.free_table();
            vec![0; room * 2]
        };
        let (mut entries, mut table) = (ManuallyDrop::new(old), ManuallyDrop::new(table));
        self.used = entries.len();
        self.entries = entries.as_mut_ptr();
        self.table = table.as_mut_ptr();
        self.room = room;
        for position in 0..self.used {
            unsafe { self.point_to(position, (*self.entries.add(position)).hash) };
        }
    }

    fn free_table(&mut self) {
        if self.room > 0 {
            drop(unsafe { Vec::from_raw_parts(self.table, self.room * 2, self.room * 2) });
        }
    }

    /// Free the memory for its entries, but not what they lead to.
    pub fn drop_entries(&mut self) {
        self.free_table();
        drop(unsafe { Vec::from_raw_parts(self.entries, self.used, self.room) });
    }

    /// Put an entry's position in the first empty place for its hash.
    #[inline]
    unsafe fn point_to(&mut self, position: usize, hash: u64) {
        let mask = self.mask();
        let mut place = hash as usize & mask;
        unsafe {
            while *self.table.add(place) != 0 {
                place = (place + 1) & mask;
            }
            *self.table.add(place) = hash & UPPER | (position as u64 + 1);
        }
    }

    /// Add an entry with a key that is not there yet.
    unsafe fn add(&mut self, key: u64, hash: u64, value: u64) -> *mut Entry {
        if self.used == self.room {
            // If many were taken out, leaving those out makes room enough.
            let crowded = self.len * 4 > self.room * 3 || self.room == 0;
            self.set_room(if crowded { self.room * 2 } else { self.room });
        }
        unsafe {
            let entry = self.entries.add(self.used);
            entry.write(Entry { hash, key, value });
            self.point_to(self.used, hash);
            self.used += 1;
            self.len += 1;
            entry
        }
    }

    /// Empty a place in the table. Later ones that would have been there move up.
    unsafe fn clear_place(&mut self, mut empty: usize) {
        let mask = self.mask();
        let mut place = empty;
        unsafe {
            loop {
                place = (place + 1) & mask;
                let found = *self.table.add(place);
                if found == 0 {
                    break;
                }
                let home = (*self.entries.add((found & !UPPER) as usize - 1)).hash as usize & mask;
                // Whether going from its home to where it is passes the empty place.
                if place.wrapping_sub(home) & mask >= place.wrapping_sub(empty) & mask {
                    *self.table.add(empty) = found;
                    empty = place;
                }
            }
            *self.table.add(empty) = 0;
        }
    }
}

/// A dict with no entries yet.
#[unsafe(no_mangle)]
pub extern "C" fn rt_dict_new(room: i64) -> *mut Dict {
    let at = take(size_of::<Dict>(), What::Dict).cast::<Dict>();
    let none = std::ptr::NonNull::dangling().as_ptr();
    let mut dict = Dict { len: 0, entries: none, used: 0, room: 0, table: std::ptr::null_mut() };
    if room > 0 {
        dict.set_room(room as usize);
    }
    unsafe { at.write(dict) };
    at
}

/// Where the value for a key goes. If the key is new, there is a 0 now. A
/// `used_up` key belongs to the dict from now on.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_place(dict: &mut Dict, key: u64, kind: &Kind, used_up: u8) -> *mut u64 {
    unsafe {
        let hash = hash(key, kind);
        let entry = match dict.find(key, hash, kind) {
            Some((_, position)) => {
                if used_up != 0 {
                    free(key, key_kind(kind));
                }
                dict.entries.add(position)
            }
            None => dict.add(if used_up != 0 { key } else { copy(key, key_kind(kind)) }, hash, 0),
        };
        &raw mut (*entry).value
    }
}

unsafe fn value(dict: &Dict, key: u64, kind: &Kind) -> Option<*mut u64> {
    unsafe { dict.find(key, hash(key, kind), kind).map(|(_, position)| &raw mut (*dict.entries.add(position)).value) }
}

unsafe fn not_there(key: u64, kind: &Kind, line: i64) -> ! {
    let mut msg = String::from("there is no ");
    unsafe { crate::values::show(key, key_kind(kind), &mut msg) };
    msg.push_str(" in this dict");
    fail(line, msg)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_at(dict: &Dict, key: u64, kind: &Kind, line: i64) -> *mut u64 {
    unsafe { value(dict, key, kind).unwrap_or_else(|| not_there(key, kind, line)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_has(dict: &Dict, key: u64, kind: &Kind) -> u8 {
    u8::from(unsafe { value(dict, key, kind) }.is_some())
}

/// A copy of what a key leads to, or `other` if it is not there. `other` is used up.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_get(dict: &Dict, key: u64, kind: &Kind, other: u64) -> u64 {
    unsafe {
        let Some(value) = value(dict, key, kind) else { return other };
        free(other, kind.item());
        copy(*value, kind.item())
    }
}

/// Take out a key, and give back what it led to.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_pop(dict: &mut Dict, key: u64, kind: &Kind, line: i64) -> u64 {
    unsafe {
        let Some((place, position)) = dict.find(key, hash(key, kind), kind) else { not_there(key, kind, line) };
        dict.clear_place(place);
        let entry = &mut *dict.entries.add(position);
        entry.hash = 0;
        free(entry.key, key_kind(kind));
        dict.len -= 1;
        let value = entry.value;
        while dict.all().last().is_some_and(|entry| entry.hash == 0) {
            dict.used -= 1;
        }
        value
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_keys(dict: &Dict, kind: &Kind) -> *mut List {
    list_of(dict.entries().map(|entry| unsafe { copy(entry.key, key_kind(kind)) }).collect())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_dict_values(dict: &Dict, kind: &Kind) -> *mut List {
    list_of(dict.entries().map(|entry| unsafe { copy(entry.value, kind.item()) }).collect())
}

// ---- what every kind of value can do

pub unsafe fn copied(from: &Dict, kind: &Kind) -> *mut Dict {
    unsafe {
        let to = rt_dict_new(from.len as i64);
        for entry in from.entries() {
            (*to).add(copy(entry.key, key_kind(kind)), entry.hash, copy(entry.value, kind.item()));
        }
        to
    }
}

pub unsafe fn free_dict(at: *mut Dict, kind: &Kind) {
    unsafe {
        let dict = &mut *at;
        if kind.fields == 3 || kind.item().on_heap() {
            for entry in dict.entries() {
                free(entry.key, key_kind(kind));
                free(entry.value, kind.item());
            }
        }
        dict.drop_entries();
        give(at.cast(), size_of::<Dict>());
    }
}

/// Put everything from one dict in another, using it up.
pub unsafe fn add_all(to: *mut Dict, from: *mut Dict, kind: &Kind) {
    unsafe {
        for entry in (*from).entries() {
            let place = rt_dict_place(&mut *to, entry.key, kind, 1);
            let old = std::mem::replace(&mut *place, entry.value);
            if old != 0 {
                free(old, kind.item());
            }
        }
        (*from).drop_entries();
        give(from.cast(), size_of::<Dict>());
    }
}

/// The order does not matter.
pub unsafe fn are_same(a: &Dict, b: &Dict, kind: &Kind) -> bool {
    let found = |entry: &Entry| unsafe { b.find(entry.key, entry.hash, kind).map(|(_, at)| (*b.entries.add(at)).value) };
    a.len == b.len && a.entries().all(|entry| found(entry).is_some_and(|value| unsafe { same(entry.value, value, kind.item()) }))
}
