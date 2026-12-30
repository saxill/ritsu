use std::hint::black_box;
fn steps(mut n: i64) -> i64 {
    let mut count = 0;
    while n != 1 {
        if n % 2 == 0 { n /= 2; } else { n = 3 * n + 1; }
        count += 1;
    }
    count
}
fn main() {
    let mut total = 0;
    for start in 1..black_box(3000000) { total += steps(start); }
    println!("{total}");
}
