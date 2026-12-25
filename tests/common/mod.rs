/// every text of up to `most` of these pieces, between which a `|` stands
pub struct Texts(pub Vec<String>);

impl Texts {
    pub fn new(pieces: &str, most: usize) -> Self {
        let (mut all, mut from) = (vec![String::new()], 0);
        for _ in 0..most {
            let last = all.len();
            for at in from..last {
                all.extend(
                    pieces
                        .split('|')
                        .map(|piece| [&all[at], piece].concat())
                        .collect::<Vec<_>>(),
                );
            }
            from = last;
        }
        Self(all)
    }
}

/// numbers by chance, others in every run; a test that fails shows the first one
pub struct Dice(pub u64);

impl Default for Dice {
    fn default() -> Self {
        use std::hash::{BuildHasher as _, RandomState};
        let seed = RandomState::new().hash_one(());
        println!("Dice({seed})");
        Self(seed)
    }
}

impl Dice {
    pub fn word(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let word = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let word = (word ^ word >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        word ^ word >> 31
    }

    pub fn below(&mut self, end: usize) -> usize {
        ((self.word() >> 32) as usize * end) >> 32
    }
}
