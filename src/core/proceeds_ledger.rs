//! Файл: core/proceeds_ledger.rs
//! Что делает: выручка сделки и её части в монетах площадок. Решение 516 (шаг 4, часть 2 удаления денежного круга):
//! валюта сети — единица учёта своей сети, курса USDC↔USDT нет — выручка продажи идёт в Deal.proceeds как есть (add).
//! Части Deal.cash_parts (выручка в монете, отличной от USDT, по курсу конверсии круга — решение арбитра 29.11.2026)
//! новыми продажами больше не пишутся; старые записи читаются как раньше: cash (выручка для возврата), ledger_of,
//! unit_of, has_unpriced. Старая сумма, ждавшая курса (CashPart.unpriced), курса больше не получит — закрытие такой
//! сделки итогом вслепую не идёт (price_pending → ошибка, ledger.rs → Halted с причиной, решение за человеком).
//! Кто вызывает: fills.rs (trade), manual_halted.rs (sold_manually), ledger.rs (finish_paused), cash_return_deal.rs,
//! cash_return_split.rs, report/deal_replay.rs.
//! От чего зависит: deal.rs.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::deal::Deal;
use super::engine::Core;
use super::types::VenueId;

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

/// Что делает: учесть выручку продажи `raw` (в валюте площадки — единице учёта её сети). Принимает: ядро (не
/// читается), сделку, площадку (не читается), сумму. Ошибок нет.
pub async fn add(_core: &Core, deal: &mut Deal, _venue: &VenueId, raw: Decimal) {
    deal.proceeds += raw;
}

/// Что делает: старые суммы, ждавшие курса USDC↔USDT (запись до решения 516), — курса нет, оценки нет. Принимает:
/// сделку. Возвращает: Ok — ждущих нет. Ошибки: текст по каждой площадке (сумма остаётся ждать решения человека).
pub fn price_pending(deal: &Deal) -> Result<(), String> {
    let why: Vec<String> = deal
        .cash_parts
        .iter()
        .filter(|p| p.unpriced > Decimal::ZERO)
        .map(|p| {
            format!(
                "{} {} на {}: курса USDC↔USDT нет (решение 516)",
                p.unpriced.normalize(),
                p.quote,
                p.venue.0
            )
        })
        .collect();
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

/// Что делает: монета выручки сделки на площадке — котируемая монета её части; части на площадке нет — монета любой
/// другой части (решение 530: все части сделки — в валюте её сети); частей нет — подпись «валюта сети не задана»
/// (возврат бывает только после продажи, а продажа записывает часть). Для подписей возврата и «не вернулись».
/// Принимает: сделку, площадку. Ошибок нет.
pub fn unit_of(deal: &Deal, venue: &VenueId) -> String {
    deal.cash_parts
        .iter()
        .find(|p| &p.venue == venue)
        .or_else(|| deal.cash_parts.first())
        .map_or_else(
            || super::net_cash::UNSET_LABEL.to_string(),
            |p| p.quote.clone(),
        )
}

/// Что делает: валюта, названная в части возврата (решение 770); не названа — как unit_of, а у сделки без частей выручки — валюта её денег на площадке (net_cash::of_deal; решения 530,
/// 770). Принимает: ядро, сделку, площадку. Ошибок нет.
pub fn unit_in(core: &super::engine::Core, deal: &Deal, venue: &VenueId) -> String {
    if let Some(cur) = super::cash_return_parts::get(deal, Some(venue)).and_then(super::cash_return_state::UsdtReturn::cur) {
        return cur.to_string();
    }
    if deal.cash_parts.is_empty() {
        return super::net_cash::label_deal(core, deal, venue);
    }
    unit_of(deal, venue)
}

#[cfg(test)]
#[path = "proceeds_ledger_tests.rs"]
mod tests;
