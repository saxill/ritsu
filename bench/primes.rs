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
fn fib(n: i64) -> i64 { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }
fn main() {
    let mut count = 0;
    for n in 0..black_box(3000000) { if is_prime(n) { count += 1; } }
    println!("{count}");
    println!("{}", fib(black_box(35)));
}
