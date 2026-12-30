//! Файл: gateway/attempt_ms.rs
//! Что делает: решение 770 — метка попытки вывода, миллисекунды: в процессе она не повторяется. ID вывода — метка и номер перевода, а длинный
//! номер биржа обрезает (KuCoin — 20 знаков): у двух частей возврата одной сделки в одну миллисекунду остался бы один ID на два вывода, и по
//! нему нашёлся бы чужой. Одна и та же миллисекунда второй раз не выдаётся — берётся следующая; обычно это просто время.
//! Кто вызывает: venues/*/transfers.rs, client_oid и client_id для вывода у bitget, htx, coinex. От чего зависит: часы. Настройки: нет.

use std::sync::atomic::{AtomicI64, Ordering};

static LAST: AtomicI64 = AtomicI64::new(0);

/// Следующая метка: сейчас, но больше всех выданных. Только память. Ошибок нет.
pub fn next() -> i64 {
    after(&LAST, chrono::Utc::now().timestamp_millis())
}

fn after(last: &AtomicI64, now: i64) -> i64 {
    let mut seen = last.load(Ordering::Relaxed);
    loop {
        let mine = now.max(seen + 1);
        match last.compare_exchange_weak(seen, mine, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return mine,
            Err(newer) => seen = newer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_moment_gives_different_marks() {
        let last = AtomicI64::new(0);
        // Та же миллисекунда, затем новая, затем часы ушли назад.
        assert_eq!([50, 50, 50, 90, 60].map(|now| after(&last, now)), [50, 51, 52, 90, 91]);
        let all = std::sync::Mutex::new(vec![]);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| (0..500).for_each(|_| { let x = after(&last, 100); all.lock().unwrap().push(x); }));
            }
        });
        let mut all = all.into_inner().unwrap();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 2000);
    }
}
