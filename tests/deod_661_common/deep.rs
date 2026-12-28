//! Обычный стакан — первые top строк (код до решения 751: другого запроса нет).
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Default)]
pub struct Deep(AtomicUsize);
impl Deep {
    pub fn set(&self, top: usize, _: &'static [u32]) { self.0.store(top, Ordering::SeqCst); }
    pub fn top(&self) -> usize { match self.0.load(Ordering::SeqCst) { 0 => usize::MAX, n => n } }
    pub fn asked(&self) -> Vec<u32> { vec![] }
}
