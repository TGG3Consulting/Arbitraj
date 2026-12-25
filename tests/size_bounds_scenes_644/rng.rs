//! Файл: tests/size_bounds_scenes_644/rng.rs
//! Что делает: генератор чисел придуманных сцен. Кто вызывает: tests/size_bounds_scenes_644.rs.

/// Генератор xorshift64 с постоянным началом.
pub struct Rng(u64);

impl Rng {
    pub fn new(start: u64) -> Self {
        Self(start)
    }
    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.unit()
    }
    pub fn log(&mut self, a: f64, b: f64) -> f64 {
        self.range(a.ln(), b.ln()).exp()
    }
    pub fn pick(&mut self, n: usize) -> usize {
        ((self.unit() * n as f64) as usize).min(n - 1)
    }
}
