//! Working with numbers, and numbers that nobody can know beforehand.

use std::cell::Cell;
use std::hash::{BuildHasher, Hasher, RandomState};

use crate::values::{List, items};
use crate::{fail, rt_fail_overflow, rt_float_to_int};

#[unsafe(no_mangle)]
pub extern "C" fn rt_int_power(a: i64, power: i64, line: i64) -> i64 {
    if power < 0 {
        fail(line, "an int can't be raised to a negative power; use a float, like 2.0 ** -1");
    }
    let made = match (a, u32::try_from(power)) {
        (0 | 1, _) if power > 0 => Some(a),
        (-1, _) => Some(if power % 2 == 0 { 1 } else { -1 }),
        (_, Ok(power)) => a.checked_pow(power),
        _ => None,
    };
    made.unwrap_or_else(|| rt_fail_overflow(line))
}

/// How many numbers range(start, end, step) gives.
#[unsafe(no_mangle)]
pub extern "C" fn rt_range_len(start: i64, end: i64, step: i64, line: i64) -> i64 {
    if step == 0 {
        fail(line, "\"range\" never ends with a step of 0");
    }
    let away = if step > 0 { i128::from(end) - i128::from(start) } else { i128::from(start) - i128::from(end) };
    let step = i128::from(step).abs();
    ((away.max(0) + step - 1) / step).min(i64::MAX.into()) as i64
}

/// a, b = xs: gives the position of the first one, if there are as many as names.
#[unsafe(no_mangle)]
pub extern "C" fn rt_unpack(len: i64, names: i64, line: i64) -> i64 {
    if len != names {
        let values = if len == 1 { "value" } else { "values" };
        fail(line, format!("there are {names} names here, but the list has {len} {values}"));
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_float_power(a: f64, power: f64, line: i64) -> f64 {
    if a == 0.0 && power < 0.0 {
        fail(line, "0.0 can't be raised to a negative power");
    }
    if a < 0.0 && a.is_finite() && power.is_finite() && power != power.floor() {
        fail(line, format!("{a:?} can't be raised to the power {power:?}, because that is not a whole number"));
    }
    a.powf(power)
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_int_abs(value: i64, line: i64) -> i64 {
    value.checked_abs().unwrap_or_else(|| rt_fail_overflow(line))
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_float_abs(value: f64, _line: i64) -> f64 {
    value.abs()
}

/// To the nearest whole number. What is exactly halfway goes to the even one,
/// as in Python. Written out because not every Windows has a function for it.
fn nearest(value: f64) -> f64 {
    let whole = value.trunc();
    let rest = (value - whole).abs();
    if rest > 0.5 || rest == 0.5 && whole % 2.0 != 0.0 { whole + 1f64.copysign(value) } else { whole }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_round(value: f64, line: i64) -> i64 {
    rt_float_to_int(nearest(value), line)
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_round_to(value: f64, places: i64, _line: i64) -> f64 {
    match places {
        // More digits than a float has.
        310.. => value,
        0.. if value.is_finite() => format!("{value:.*}", places as usize).parse().unwrap_or(value),
        -308..0 if value.is_finite() => {
            let step = 10f64.powi(-places as i32);
            nearest(value / step) * step
        }
        0.. => value,
        _ => 0.0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_sum_int(list: *const List, line: i64) -> i64 {
    let sum = unsafe { items(list) }.iter().try_fold(0i64, |sum, item| sum.checked_add(*item as i64));
    sum.unwrap_or_else(|| rt_fail_overflow(line))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_sum_float(list: *const List, _line: i64) -> f64 {
    // Not `sum`, which starts from -0.0.
    unsafe { items(list) }.iter().fold(0.0, |sum, item| sum + f64::from_bits(*item))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_any(list: *const List, _line: i64) -> u8 {
    u8::from(unsafe { items(list) }.iter().any(|item| *item != 0))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_all(list: *const List, _line: i64) -> u8 {
    u8::from(unsafe { items(list) }.iter().all(|item| *item != 0))
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_floor(value: f64, line: i64) -> i64 {
    rt_float_to_int(value.floor(), line)
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_ceil(value: f64, line: i64) -> i64 {
    // Not `ceil`, for the same reason as `nearest`.
    rt_float_to_int(-(-value).floor(), line)
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_sqrt(value: f64, line: i64) -> f64 {
    if value < 0.0 {
        fail(line, format!("{value:?} has no square root, because it is below 0"));
    }
    value.sqrt()
}

macro_rules! plain {
    ($($name:ident $work:ident)*) => {
        $(#[unsafe(no_mangle)]
        pub extern "C" fn $name(value: f64) -> f64 {
            value.$work()
        })*
    };
}
plain!(rt_math_sin sin rt_math_cos cos rt_math_tan tan rt_math_atan atan rt_math_exp exp);

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_atan2(y: f64, x: f64) -> f64 {
    y.atan2(x)
}

fn between_ones(name: &str, value: f64, line: i64) {
    if value.abs() > 1.0 {
        fail(line, format!("{name} needs a number from -1 to 1, not {value:?}"));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_asin(value: f64, line: i64) -> f64 {
    between_ones("asin", value, line);
    value.asin()
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_acos(value: f64, line: i64) -> f64 {
    between_ones("acos", value, line);
    value.acos()
}

fn above_zero(value: f64, line: i64) {
    if value <= 0.0 {
        fail(line, format!("{value:?} has no logarithm, because it is not above 0"));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_log(value: f64, line: i64) -> f64 {
    above_zero(value, line);
    value.ln()
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_math_log10(value: f64, line: i64) -> f64 {
    above_zero(value, line);
    value.log10()
}

/// Windows has no function for this. Taking the power of two apart first keeps
/// the answer exact for 2, 4, 8 and so on.
#[unsafe(no_mangle)]
pub extern "C" fn rt_math_log2(value: f64, line: i64) -> f64 {
    above_zero(value, line);
    if !value.is_normal() {
        return value.ln() / std::f64::consts::LN_2;
    }
    let bits = value.to_bits();
    let power = (bits >> 52) as i64 - 1023;
    let rest = f64::from_bits(bits & (1 << 52) - 1 | 1023 << 52);
    power as f64 + rest.ln() / std::f64::consts::LN_2
}

// ---- random

thread_local! {
    static RANDOM: Cell<Option<u64>> = const { Cell::new(None) };
}

/// A number from the system that is different each time.
pub fn unexpected() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// The next random number (SplitMix64).
fn next() -> u64 {
    let state = RANDOM.get().unwrap_or_else(unexpected).wrapping_add(0x9e37_79b9_7f4a_7c15);
    RANDOM.set(Some(state));
    let a = (state ^ state >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let b = (a ^ a >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    b ^ b >> 31
}

/// For work that is done in parallel: a number to begin with that is as random
/// as any other, and where this thread was.
pub fn new_row() -> (u64, Option<u64>) {
    (next(), RANDOM.get())
}

/// Each piece of work has its own row of random numbers, so that they do not
/// depend on which piece is faster.
pub fn use_row(start: u64, piece: u64) {
    RANDOM.set(Some(start ^ piece.wrapping_mul(0xd6e8_feb8_6659_fd93)));
}

pub fn go_on(row: Option<u64>) {
    RANDOM.set(row);
}

/// A random number from 0 up to, but not including, `end`. Each is as likely.
pub fn below(end: u64) -> u64 {
    loop {
        let wide = u128::from(next()) * u128::from(end);
        // The few that would make some numbers likelier are drawn again.
        if wide as u64 >= end.wrapping_neg() % end {
            return (wide >> 64) as u64;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_random_seed(number: i64) {
    RANDOM.set(Some(number as u64));
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_random_float() -> f64 {
    (next() >> 11) as f64 / (1u64 << 53) as f64
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_random_int(low: i64, high: i64, line: i64) -> i64 {
    if low > high {
        fail(line, format!("there is no number from {low} to {high}"));
    }
    let more = match (high.wrapping_sub(low) as u64).checked_add(1) {
        Some(count) => below(count),
        None => next(),
    };
    low.wrapping_add(more as i64)
}
