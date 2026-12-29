//! f"...": putting values in a text, each shown the way that was asked for.

use crate::values::{Kind, Str, digits, join, show, text, with_room};

/// How to show a value. Must match `packed` in src/codegen.rs.
struct Look {
    width: usize,
    /// 0 for the usual side: numbers right, everything else left.
    side: u64,
    zeros: bool,
    commas: bool,
    percent: bool,
    decimals: Option<usize>,
}

impl Look {
    fn new(packed: u64) -> Look {
        let bit = |at: u32| packed >> at & 1 != 0;
        Look {
            width: packed as usize & 0x3ff,
            side: packed >> 10 & 3,
            zeros: bit(12),
            commas: bit(13),
            percent: bit(14),
            decimals: (packed as usize >> 15).checked_sub(1),
        }
    }

    unsafe fn put(&self, at: *mut Str, shown: &str, is_number: bool) -> *mut Str {
        let missing = self.width.saturating_sub(shown.chars().count());
        if missing == 0 {
            return unsafe { join(at, shown, true) };
        }
        if self.zeros {
            // Between the sign and the first digit.
            let (sign, rest) = shown.split_at(usize::from(shown.starts_with('-')));
            return unsafe { join(at, &format!("{sign}{}{rest}", "0".repeat(missing)), true) };
        }
        let before = match self.side {
            1 => 0,
            3 => missing / 2,
            0 if !is_number => 0,
            _ => missing,
        };
        unsafe { join(at, &format!("{}{shown}{}", " ".repeat(before), " ".repeat(missing - before)), true) }
    }

    /// 1234567.5 becomes 1,234,567.5
    fn with_commas(&self, shown: String) -> String {
        if !self.commas {
            return shown;
        }
        let start = usize::from(shown.starts_with('-'));
        let end = shown[start..].find(|c: char| !c.is_ascii_digit()).map_or(shown.len(), |at| at + start);
        let mut out = shown[..start].to_string();
        for (i, digit) in shown[start..end].chars().enumerate() {
            if i > 0 && (end - start - i) % 3 == 0 {
                out.push(',');
            }
            out.push(digit);
        }
        out + &shown[end..]
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_mix_new(room: i64) -> *mut Str {
    with_room(room as usize)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_mix_int(at: *mut Str, value: i64, look: u64) -> *mut Str {
    let mut room = [0; 20];
    let shown = digits(value, &mut room);
    if look == 0 {
        return unsafe { join(at, shown, true) };
    }
    let look = Look::new(look);
    unsafe { look.put(at, &look.with_commas(shown.to_string()), true) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_mix_float(at: *mut Str, value: f64, look: u64) -> *mut Str {
    let look = Look::new(look);
    let value = if look.percent { value * 100.0 } else { value };
    let mut shown = match look.decimals {
        Some(decimals) => format!("{value:.decimals$}"),
        None => format!("{value:?}"),
    };
    shown = look.with_commas(shown);
    if look.percent {
        shown.push('%');
    }
    unsafe { look.put(at, &shown, true) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_mix_bool(at: *mut Str, value: u8, look: u64) -> *mut Str {
    unsafe { Look::new(look).put(at, if value != 0 { "True" } else { "False" }, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_mix_str(at: *mut Str, value: *const Str, look: u64) -> *mut Str {
    unsafe { Look::new(look).put(at, text(value), false) }
}

/// A list, a dict or a group, as "print" shows it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_mix_value(at: *mut Str, word: u64, kind: &Kind, look: u64) -> *mut Str {
    let mut shown = String::new();
    unsafe {
        show(word, kind, &mut shown);
        Look::new(look).put(at, &shown, false)
    }
}
