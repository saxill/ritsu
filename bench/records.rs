use std::hint::black_box;
struct City { name: String, temp: i64 }
fn make(n: i64) -> Vec<City> {
    let mut cities = Vec::new();
    let mut seed: i64 = 7;
    for i in 0..n {
        seed = (seed * 1103515 + 12345) % 2147483648;
        cities.push(City { name: format!("city {i}"), temp: seed % 1000 });
    }
    cities
}
fn total(cities: &[City]) -> i64 {
    let mut sum = 0;
    for c in cities { if c.temp > 500 { sum += c.temp + c.name.chars().count() as i64; } }
    sum
}
fn main() {
    let mut cities = make(black_box(1000000));
    let mut sum = 0;
    for _ in 0..20 { sum += total(black_box(&cities)); }
    println!("{sum}");
    cities.sort_by_key(|c| c.temp);
    println!("{} {}", cities[0].name, cities[cities.len() - 1].name);
    let mut nums = Vec::new();
    for i in 0..black_box(5000000i64) { nums.push(i * 3 % 1000); }
    let mut seen = 0;
    for _ in 0..20 { for n in black_box(&nums) { seen += n; } }
    println!("{seen}");
    let mut text = String::new();
    for _ in 0..black_box(2000000) { text += "ab"; }
    println!("{}", text.chars().count());
}
