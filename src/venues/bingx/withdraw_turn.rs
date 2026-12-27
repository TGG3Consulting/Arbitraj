//! Файл: venues/bingx/withdraw_turn.rs
//! Что делает: решение 710 — выводы счёта BingX уходят строго по одному. Следующая заявка — не раньше GAP после ответа на
//! прошлую. Живой случай 25.12.2026 (ARTX, 18:11): две заявки за 0,2 с — вторая отклонена (код 100202 «Insufficient
//! balance»), монеты сделки остались на фондовом счёте; 25–26.12 три заявки за 0,6 с — блокировка пути на 5 минут (100410).
//! - take — ход: замок держится до ответа биржи (или отмены запроса), конец хода отмечает Drop;
//! - монета сделки раньше возврата денег: возврат, дождавшийся хода, уступает его ждущим монетам.
//!
//! Очередь общая на процесс: адаптер BingX в процессе один, счёт у него один. Другие процессы и сайт биржи она не видит.
//! Кто вызывает: transfers.rs (withdraw). От чего зависит: tokio. Настройки: нет.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, MutexGuard};

/// Конец прошлого хода; None — заявок ещё не было.
static LAST: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(Default::default);
/// Сколько выводов монет ждут хода.
static COINS: AtomicUsize = AtomicUsize::new(0);

/// Ход. Пока жив — других заявок нет.
pub struct Turn(MutexGuard<'static, Option<Instant>>);

impl Drop for Turn {
    fn drop(&mut self) {
        *self.0 = Some(Instant::now());
    }
}

/// Отметка «монета ждёт хода»: снимается и при отмене ожидания.
struct Waiting;

impl Waiting {
    fn new() -> Self {
        COINS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        COINS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Что делает: ждёт ход. Принимает: монета ли это (false — деньги, возврат), шаг между заявками. Возвращает: ход и сколько
/// ждали. Ошибок нет.
pub async fn take(coin: bool, gap: Duration) -> (Turn, Duration) {
    let t0 = Instant::now();
    let _mark = coin.then(Waiting::new);
    loop {
        // Замок честный: кто раньше встал, тот раньше получит; уступивший встаёт в конец.
        let last = LAST.lock().await;
        let left = last.map_or(Duration::ZERO, |t| gap.saturating_sub(t.elapsed()));
        if !left.is_zero() {
            tokio::time::sleep(left).await;
        }
        if coin || COINS.load(Ordering::Acquire) == 0 {
            return (Turn(last), t0.elapsed());
        }
        drop(last);
    }
}
