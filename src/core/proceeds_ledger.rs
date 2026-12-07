//! Файл: core/proceeds_ledger.rs
//! Что делает: выручка сделки в единице учёта (решение арбитра 29.11.2026, аудит USDT/USDC). Продажа сделки на площадке,
//! чья котируемая монета (venue.quote_asset) не единица учёта LEDGER_QUOTE (base_dex — USDC: перегон застрявшей монеты
//! на base_dex, позиция остатка круга, «Продано вручную»), пишет в Deal.proceeds сумму в USDT по курсу конверсии
//! денежного круга на момент продажи (ledger_rate.rs: стакан USDC/USDT биржи круга, sell_within с комиссией), а сырые
//! суммы в монете площадки — в Deal.cash_parts (по площадке): по ним считает возврат выручки (usdt_return_deal.rs,
//! usdt_return_split.rs). Итог сделки, result_if, пере-замер, оценка позиции, лимиты дня и просадки — только в USDT.
//! Курса нет — сырая сумма ждёт курса (CashPart.unpriced) с записью в хронологию и журнал; закрытие сделки пробует
//! курс ещё раз, нет — сделка не закрывается итогом вслепую (ledger.rs → Halted с причиной).
//! Площадка в единице учёта (BSC) или монета площадки не задана — как раньше: proceeds += сумма, cash_parts пуст.
//! Кто вызывает: fills.rs (trade), manual_halted.rs (sold_manually), ledger.rs (finish_paused), usdt_return_deal.rs,
//! usdt_return_split.rs, usdt_return_circle.rs.
//! От чего зависит: ledger_rate.rs, settlement_market.rs (ticker), deal.rs.
//! Настройки: venue.quote_asset (только чтение).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::deal::Deal;
use super::engine::Core;
use super::types::VenueId;
use crate::settings::evm_profiles::LEDGER_QUOTE;
use crate::storage::journal::Level;

/// Выручка сделки на одной площадке в монете, отличной от единицы учёта.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CashPart {
    pub venue: VenueId,
    /// Котируемая монета площадки на момент продажи (venue.quote_asset).
    pub quote: String,
    /// Вся выручка на площадке в её монете (вместе с unpriced).
    pub raw: Decimal,
    /// Сколько USDT записано в Deal.proceeds за оценённую часть (raw − unpriced).
    pub ledger: Decimal,
    /// Часть raw, которой курс ещё не нашёлся (в Deal.proceeds её нет).
    #[serde(default)]
    pub unpriced: Decimal,
}

/// Что делает: учесть выручку продажи `raw` (в монете площадки `venue`). Принимает: ядро, сделку, площадку, сумму.
/// Ошибок нет: курса нет — сумма ждёт курса (unpriced), строка в хронологию и журнал core.ledger.
pub async fn add(core: &Core, deal: &mut Deal, venue: &VenueId, raw: Decimal) {
    if raw.is_zero() {
        return;
    }
    let quote = match super::settlement_market::ticker(core, venue) {
        Ok(q) if q != LEDGER_QUOTE => q,
        // Единица учёта или монета не задана — как до решения: сумма площадки и есть USDT.
        _ => {
            deal.proceeds += raw;
            return;
        }
    };
    let i = part(deal, venue, &quote);
    deal.cash_parts[i].raw += raw;
    match super::ledger_rate::rate(core, venue, raw).await {
        Ok(r) => {
            let v = raw * r;
            deal.cash_parts[i].ledger += v;
            deal.proceeds += v;
            deal.note(format!(
                "Выручка {} {quote} на {} — в учёт {} {LEDGER_QUOTE} по курсу конверсии {}",
                raw.normalize(),
                venue.0,
                v.round_dp(6),
                r.normalize()
            ));
        }
        Err(e) => {
            deal.cash_parts[i].unpriced += raw;
            unpriced_note(core, deal, venue, raw, &quote, &e).await;
        }
    }
}

/// Что делает: оценить ждущие курса суммы (перед закрытием сделки). Принимает: ядро, сделку. Возвращает: Ok — ждущих
/// нет. Ошибки: текст — курса нет хотя бы у одной площадки (её сумма остаётся ждать).
pub async fn price_pending(core: &Core, deal: &mut Deal) -> Result<(), String> {
    let mut why = vec![];
    for i in 0..deal.cash_parts.len() {
        let (venue, quote, u) = {
            let p = &deal.cash_parts[i];
            (p.venue.clone(), p.quote.clone(), p.unpriced)
        };
        if u <= Decimal::ZERO {
            continue;
        }
        match super::ledger_rate::rate(core, &venue, u).await {
            Ok(r) => {
                let v = u * r;
                let p = &mut deal.cash_parts[i];
                p.unpriced = Decimal::ZERO;
                p.ledger += v;
                deal.proceeds += v;
                deal.note(format!(
                    "Выручка {} {quote} на {} оценена: {} {LEDGER_QUOTE} по курсу конверсии {}",
                    u.normalize(),
                    venue.0,
                    v.round_dp(6),
                    r.normalize()
                ));
            }
            Err(e) => why.push(format!("{} {quote} на {}: {e}", u.normalize(), venue.0)),
        }
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(why.join("; "))
    }
}

/// Что делает: есть ли выручка, ждущая курса. Принимает: сделку. Ошибок нет.
pub fn has_unpriced(deal: &Deal) -> bool {
    deal.cash_parts.iter().any(|p| p.unpriced > Decimal::ZERO)
}

/// Что делает: выручка сделки в монетах площадок (для возврата): proceeds без USDT-оценок частей плюс их сырые суммы.
/// У сделки без частей (BSC) — proceeds. Принимает: сделку. Ошибок нет.
pub fn cash(deal: &Deal) -> Decimal {
    deal.cash_parts
        .iter()
        .fold(deal.proceeds, |s, p| s - p.ledger + p.raw)
}

/// Что делает: USDT, записанные в итог за `amount` монеты площадки `venue` (по средней оценке её части). Площадки без
/// части (единица учёта) — amount. Принимает: сделку, площадку, сумму. Возвращает: None — у части нет оценённой суммы.
/// Ошибок нет.
pub fn ledger_of(deal: &Deal, venue: &VenueId, amount: Decimal) -> Option<Decimal> {
    let Some(p) = deal.cash_parts.iter().find(|p| &p.venue == venue) else {
        return Some(amount);
    };
    let priced = p.raw - p.unpriced;
    (priced > Decimal::ZERO).then(|| amount * p.ledger / priced)
}

/// Что делает: монета выручки сделки на площадке — котируемая монета её части; части нет — единица учёта (выручка там
/// в USDT). Для подписей возврата и «не вернулись». Принимает: сделку, площадку. Ошибок нет.
pub fn unit_of(deal: &Deal, venue: &VenueId) -> String {
    deal.cash_parts
        .iter()
        .find(|p| &p.venue == venue)
        .map_or_else(|| LEDGER_QUOTE.to_string(), |p| p.quote.clone())
}

/// Индекс части площадки (новая — в конец). Ошибок нет.
fn part(deal: &mut Deal, venue: &VenueId, quote: &str) -> usize {
    if let Some(i) = deal.cash_parts.iter().position(|p| &p.venue == venue) {
        return i;
    }
    deal.cash_parts.push(CashPart {
        venue: venue.clone(),
        quote: quote.to_string(),
        raw: Decimal::ZERO,
        ledger: Decimal::ZERO,
        unpriced: Decimal::ZERO,
    });
    deal.cash_parts.len() - 1
}

/// Строка «курс неизвестен» в хронологию и журнал. Ошибок нет.
async fn unpriced_note(core: &Core, deal: &mut Deal, v: &VenueId, raw: Decimal, q: &str, e: &str) {
    let text = format!(
        "Выручка {} {q} на {} не переведена в {LEDGER_QUOTE} ({e}) — ждёт курса; итог сделки без неё не подводится",
        raw.normalize(),
        v.0
    );
    deal.note(text.clone());
    let t = format!("{}: {text}", deal.id);
    core.inner
        .deps
        .log(Level::Warn, "core.ledger", Some(&v.0), t, None)
        .await;
}

#[cfg(test)]
#[path = "proceeds_ledger_tests.rs"]
mod tests;
