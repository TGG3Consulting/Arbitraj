//! Файл: gateway/private_miss.rs
//! Что делает: решение 627 — почему закрытая покупка монеты Ethereum этим кошельком не начинается; одно место для адаптера и
//! ядра (К8). (1) coin.late_buy: прошлая покупка вошла после закрытия сделки — стоп до ответа человека (настройка монеты,
//! ставит venues/bsc_dex/closed/stop.rs). (2) Пауза после send.private_miss_max невходов подряд: счёт и срок — память
//! процесса, после перезапуска с нуля; считает адаптер. Ядро по той же памяти отсеивает монету до расчёта
//! (core/private_buy_gate.rs), значение coin.late_buy оно читает само (stop). Запросов и ожиданий нет.
//! Кто вызывает: venues/bsc_dex/closed/stop.rs, core/private_buy_gate.rs. От чего зависит: settings/store.rs.
//! Настройки: coin.late_buy [монета].

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::settings::scope::Scope;
use crate::settings::store::Store;

/// Настройка стопа.
pub const LATE: &str = "coin.late_buy";
/// Что сделать человеку и где.
pub const HOW: &str = "Продайте или переведите эти монеты сами, затем снимите стоп: экран «Монеты» → «Вошло после закрытия сделки» → \
                       «Снять стоп» (настройка coin.late_buy)";

/// Невходов подряд и до какого момента пауза.
type Count = (u64, Option<Instant>);

/// (площадка, кошелёк, монета) → невходы подряд.
static MISSES: LazyLock<Mutex<HashMap<String, Count>>> = LazyLock::new(Default::default);

/// Чья покупка: площадка, кошелёк, id монеты в настройках (core/coin_key.rs scope_id).
#[derive(Debug, Clone, Copy)]
pub struct Who<'a> {
    pub venue: &'a str,
    pub account: Option<&'a str>,
    pub coin: &'a str,
}

impl Who<'_> {
    fn key(&self) -> String {
        format!("{}|{}|{}", self.venue, self.account.unwrap_or_default(), self.coin)
    }

    /// Метка кошелька в тексте стопа. Ошибок нет.
    pub fn mark(&self) -> String {
        format!("кошелёк {}: ", self.account.unwrap_or("—"))
    }

    /// Стоп после поздно вошедшей покупки: причина словами или None. Принимает: настройки, тикер. Ошибок нет.
    pub fn late(&self, s: &Store, ticker: &str) -> Option<String> {
        self.stop(s.get_exact(LATE, &Scope::Coin(self.coin.into())), ticker)
    }

    /// То же по уже прочитанному значению coin.late_buy монеты. Ошибок нет.
    pub fn stop(&self, value: Option<Value>, ticker: &str) -> Option<String> {
        let v = value?;
        let text = v.as_str().filter(|t| t.contains(&self.mark()))?;
        Some(format!("Покупки {ticker} этим кошельком стоят до ответа человека: {text}. {HOW}"))
    }

    /// Пауза после невходов подряд: причина словами или None. Без остатка секунд: причина на экране не мелькает. Ошибок нет.
    pub fn paused(&self, ticker: &str) -> Option<String> {
        let until = MISSES.lock().unwrap_or_else(|p| p.into_inner()).get(&self.key())?.1?;
        (until > Instant::now()).then(|| {
            format!("Покупки {ticker} этим кошельком на паузе: закрытые покупки не вошли send.private_miss_max раз подряд (send.private_miss_pause_s)")
        })
    }

    /// Ещё один невход. Принимает: предел подряд, паузу. Возвращает: (который подряд, встала ли пауза). Ошибок нет.
    pub fn miss(&self, max: u64, pause: Duration) -> (u64, bool) {
        let mut m = MISSES.lock().unwrap_or_else(|p| p.into_inner());
        let c = m.entry(self.key()).or_default();
        c.0 += 1;
        let n = c.0;
        if n >= max {
            *c = (0, Some(Instant::now() + pause));
        }
        (n, n >= max)
    }

    /// Покупка вошла — счёт с нуля. Ошибок нет.
    pub fn bought(&self) {
        MISSES.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.key());
    }
}
