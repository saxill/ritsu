use std::collections::HashMap;
use std::hint::black_box;
fn main() {
    let words: Vec<String> = (0..black_box(2000000u64)).map(|i| format!("w{}", (i * 7919) % 50000)).collect();
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for _ in 0..5 {
        for word in &words { *counts.entry(word).or_insert(0) += 1; }
    }
    println!("{} {}", counts.len(), counts["w0"]);
}
