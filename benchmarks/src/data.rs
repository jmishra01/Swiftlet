//! Generates the JSON texts. They are the same on every run.

use std::fmt::Write;

const WORDS: [&str; 10] = [
    "alpha",
    "beta",
    "gamma",
    "delta",
    "naïve",
    "zürich",
    r#"\"quoted\""#,
    r"back\\slash",
    r"line\nbreak",
    "東京",
];

/// A xorshift generator, which is random enough here and needs no dependency.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    fn fraction(&mut self) -> f64 {
        self.below(1 << 50) as f64 / (1u64 << 50) as f64
    }

    fn string(&mut self) -> String {
        let count = 1 + self.below(6);
        let words: Vec<&str> = (0..count)
            .map(|_| WORDS[self.below(WORDS.len() as u64) as usize])
            .collect();
        format!("\"{}\"", words.join(" "))
    }
}

/// Returns an array of records that is at least `size` bytes long.
pub fn json(size: usize) -> String {
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    let mut text = String::from("[");
    let mut id = 0;
    while text.len() < size {
        if id > 0 {
            text.push_str(", ");
        }
        let name = random.string();
        let score = random.fraction() * 2000.0 - 1000.0;
        let tiny = random.fraction() * 1e-9;
        let active = random.below(2) == 0;
        let tags: Vec<String> = (0..random.below(5)).map(|_| random.string()).collect();
        let (x, y) = (random.below(199) as i64 - 99, random.fraction());
        write!(
            text,
            r#"{{"id": {id}, "name": {name}, "score": {score:.3}, "tiny": {tiny:e}, "active": {active}, "parent": null, "tags": [{}], "empty": {{}}, "pos": {{"x": {x}, "y": [{y}, [{}]]}}}}"#,
            tags.join(", "),
            random.below(10),
        )
        .unwrap();
        id += 1;
    }
    text.push(']');
    text
}
