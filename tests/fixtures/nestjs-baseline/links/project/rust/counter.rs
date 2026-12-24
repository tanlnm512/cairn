pub trait Tally {
    fn bump(&mut self) -> u32;
}

pub struct Counter {
    value: u32,
}

impl Counter {
    pub fn new() -> Self {
        Counter { value: 0 }
    }
}

impl Tally for Counter {
    fn bump(&mut self) -> u32 {
        self.value += 1;
        self.value
    }
}

pub fn bump_twice() -> u32 {
    let mut counter = Counter::new();
    counter.bump();
    counter.bump()
}
