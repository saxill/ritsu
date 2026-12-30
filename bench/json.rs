// Needs the serde crates, so speed.py builds it with cargo.
use serde::{Deserialize, Serialize};
use std::hint::black_box;

#[derive(Serialize, Deserialize, PartialEq)]
struct City { name: String, temp: f64, tags: Vec<String> }

fn main() {
    let cities: Vec<City> = (0..black_box(300000))
        .map(|i| City { name: format!("city {i}"), temp: i as f64 / 7.0, tags: vec!["hot".into(), "dry".into()] })
        .collect();
    let mut total = 0;
    let mut back: Vec<City> = Vec::new();
    for _ in 0..3 {
        let text = serde_json::to_string(&cities).unwrap();
        back = serde_json::from_str(&text).unwrap();
        total += text.len() + back.len();
    }
    println!("{} {}", total > 0, back == cities);
}
