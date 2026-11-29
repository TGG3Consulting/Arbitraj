//! Файл: core/presell_seen.rs
//! Что делает: видимость каждого случая, когда монеты в симуляции продажи до покупки не «нарисованы» подменой баланса
//! (решение 407), и объём проверялся чужими балансами (решение 380). Живой бот 29.11.2026 (сборка cb03daa5e), CREO
//! mexc → bsc_dex: план 268 869.8 CREO урезан до 46 842.19 (сумма CREO в пулах вне маршрута), прибыль 38.05 → 9.85
//! USDT; владелец узнал об этом по карточке сделки, а не сразу. Теперь:
//! - событие Telegram coin.presell_cut (notify.event.enabled — экран «Уведомления»): монета, направление, хотели и
//!   проверено, прибыль до и после, вид причины (Off / Node / Unproven / TooWide — core/types/presell.rs NoCredit),
//!   текст адаптера и что делать; одно на монету и площадку продажи до смены вида причины (повтор той же причины —
//!   только счётчик, без сообщения);
//! - список на экране «Монеты» (GET /api/coins/presell-cuts → ui/src/components/PresellCuts.svelte): последняя
//!   запись по монете и площадке, сколько раз, причина. В памяти процесса: после перезапуска — с нуля (журнал
//!   core.precheck хранит каждую запись).
//!
//! Кто вызывает: core/precheck_dex_sell.rs и core/precheck_settle_sell.rs (check — после урезания и при отказе),
//! api/coins.rs (presell_cuts).
//! От чего зависит: core/types (Direction, PresellShort, NoCredit), costs.rs (Calc), deps.rs (notify).
//! Настройки: notify.event.enabled [событие coin.presell_cut] (через notify); своих нет.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{Direction, NoCredit, PresellShort, VenueId};

use super::costs::Calc;
use super::engine::Core;

/// Код события (notify/catalog.rs).
pub const CODE: &str = "coin.presell_cut";

/// Последний случай по монете и площадке продажи.
#[derive(Debug, Clone, Serialize)]
pub struct Cut {
    pub ticker: String,
    pub address: Option<String>,
    pub buy_on: VenueId,
    pub sell_on: VenueId,
    /// Монет продажи в плане до урезания и сколько проверено (источники).
    pub want: Decimal,
    pub checked: Decimal,
    /// Прибыль плана до урезания и после (None — после урезания сделки нет).
    pub profit_was: Decimal,
    pub profit_now: Option<Decimal>,
    pub kind: Option<NoCredit>,
    /// Вид причины словами и что делать.
    pub kind_text: String,
    pub todo: String,
    /// Почему подмены не было — текст адаптера.
    pub why: String,
    pub at: DateTime<Utc>,
    pub count: u64,
}

/// Память случаев (Inner.presell_seen).
#[derive(Default)]
pub struct Seen(Mutex<HashMap<(VenueId, String), Cut>>);

/// Вид причины словами и что делать. Принимает: вид (None — адаптер не указал). Ошибок нет.
pub fn explain(kind: Option<NoCredit>) -> (&'static str, &'static str) {
    match kind {
        Some(NoCredit::Off) => (
            "подмена баланса выключена",
            "задать presell.balance_slot_scan у площадки DEX (экран «Настройки»)",
        ),
        Some(NoCredit::Node) => (
            "сбой узла при проверке поля баланса на блоке сделки",
            "проверить узел площадки DEX («Проверить подключение»); при повторах — передать разработчику",
        ),
        Some(NoCredit::Unproven) => (
            "поле баланса не доказано (вычисляемый баланс: рефлексия, ребейз; упакованное слово; неизвестное устройство)",
            "подмена у этой монеты невозможна без формулы токена — объём ограничен чужими балансами; передать \
             разработчику адрес монеты и причину",
        ),
        Some(NoCredit::TooWide) => (
            "объём больше разрядности поля баланса токена",
            "ограничение самого токена — действий не нужно",
        ),
        None => (
            "адаптер не указал причину",
            "передать разработчику запись журнала core.precheck",
        ),
    }
}

impl Seen {
    /// Запомнить случай. Принимает: новую запись (count не важен). Возвращает: true — вид причины новый для монеты и
    /// площадки (слать событие). Ошибок нет.
    pub fn note(&self, c: Cut) -> bool {
        let mut m = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let key = (
            c.sell_on.clone(),
            c.address.clone().unwrap_or_else(|| c.ticker.clone()),
        );
        let (fresh, count) = match m.get(&key) {
            Some(old) => (old.kind != c.kind, old.count + 1),
            None => (true, 1),
        };
        m.insert(key, Cut { count, ..c });
        fresh
    }

    /// Все случаи, новые сверху. Ошибок нет.
    pub fn list(&self) -> Vec<Cut> {
        let m = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<Cut> = m.values().cloned().collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.at));
        v
    }
}

/// Случай урезания по чужим балансам (см. шапку). Принимает: ядро, направление, план до урезания, что сказал адаптер,
/// план после урезания (None — сделки нет). Ошибок нет.
pub async fn record(
    core: &Core,
    d: &Direction,
    plan: &Calc,
    short: &PresellShort,
    now: Option<&Calc>,
) {
    let (kind_text, todo) = explain(short.no_credit);
    let c = Cut {
        ticker: d.asset.ticker.clone(),
        address: d.asset.contract.map(|a| format!("{a:#x}")),
        buy_on: d.buy_on.clone(),
        sell_on: d.sell_on.clone(),
        want: plan.sell_qty,
        checked: short.fundable,
        profit_was: plan.profit_usd,
        profit_now: now.map(|c| c.profit_usd),
        kind: short.no_credit,
        kind_text: kind_text.into(),
        todo: todo.into(),
        why: short.credit_why.clone(),
        at: Utc::now(),
        count: 0,
    };
    let text = text(&c, &super::precheck_dex_cut::unit(core, plan));
    if core.inner.presell_seen.note(c) {
        core.inner
            .deps
            .notify(CODE, Some(&d.sell_on.0), &text)
            .await;
    }
}

/// Текст события. Принимает: случай, валюту прибыли. Ошибок нет.
pub fn text(c: &Cut, unit: &str) -> String {
    let after = c.profit_now.map_or_else(
        || "сделки нет".to_string(),
        |p| format!("прибыль {} {unit}", p.round_dp(4)),
    );
    format!(
        "{} ({} → {}): монеты в симуляции не нарисованы — объём урезан до чужих балансов: хотели продать {} монет, \
         проверено не больше {}; прибыль плана {} {unit} → {after}. Причина: {}{}. Что делать: {}",
        c.ticker,
        c.buy_on.0,
        c.sell_on.0,
        c.want.normalize(),
        c.checked.normalize(),
        c.profit_was.round_dp(4),
        c.kind_text,
        if c.why.is_empty() {
            String::new()
        } else {
            format!(" ({})", c.why)
        },
        c.todo
    )
}

impl Core {
    /// Случаи урезания по чужим балансам для экрана «Монеты» (GET /api/coins/presell-cuts), новые сверху. Ошибок нет.
    pub fn presell_cuts(&self) -> Vec<Cut> {
        self.inner.presell_seen.list()
    }
}

#[cfg(test)]
#[path = "presell_seen_tests.rs"]
mod tests;
