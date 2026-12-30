use std::hint::black_box;
fn is_prime(n: i64) -> bool {
    if n < 2 { return false; }
    let mut d = 2;
    while d * d <= n {
        if n % d == 0 { return false; }
        d += 1;
    }
    true
}
fn count(start: i64, end: i64) -> i64 { (start..end).filter(|&n| is_prime(n)).count() as i64 }
fn main() {
    let size = black_box(187500);
    let total: i64 = std::thread::scope(|scope| {
        let parts: Vec<_> = (0..64).map(|part| scope.spawn(move || count(part * size, (part + 1) * size))).collect();
        parts.into_iter().map(|part| part.join().unwrap()).sum()
    });
    println!("{total}");
}
