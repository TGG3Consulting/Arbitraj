//! Файл: core/ledger_rate.rs
//! Что делает: пересчёт денег площадки (её котируемая монета venue.quote_asset) в единицу учёта
//! (settings::evm_profiles::LEDGER_QUOTE) по живому курсу конверсии денежного круга. Нужен там, где деньги разных
//! площадок складываются или сравниваются (оценка продажи trade_ops::sell_quote_source, «Запросить цену»
//! manual_price.rs, перегон relay_value.rs): у base_dex выручка в USDC, у биржи — в USDT, считать их 1:1 нельзя.
//! - монета площадки = единица учёта (BSC, Base с USDT) — курс 1, без запросов: поведение BSC не меняется;
//! - иначе — площадка DEX с расчётным контрактом (settlement_market::Market): продажа суммы на бирже денежного круга
//!   (settlement_quotes::sell_within — тот же стакан, правила пары и комиссия аккаунта, что у конверсии круга);
//!   курс = получено в единице учёта / списано монеты площадки;
//! - курса нет (нет биржи круга, стакана, глубины, валюта круга ≠ единица учёта) — ошибка «курс X→USDT неизвестен»:
//!   не торгуем вслепую.
//!
//! Кто вызывает: core/trade_ops.rs, core/manual_price.rs, core/sale_preview.rs, core/relay_value.rs, core/relay.rs,
//! core/proceeds_ledger.rs (выручка сделки), core/cycle_ledger.rs (цикл DEX ↔ DEX), core/remeasure.rs (of_at),
//! core/usdt_return_circle_cost.rs (затраты круга в оценке перегона).
//! От чего зависит: settlement_market.rs (Market, ticker), settlement_quotes.rs (sell_within), daily_venue.rs, engine.rs.
//! Настройки: свои нет (venue.quote_asset, dex.settlement_contract — читают Market и ticker).

use rust_decimal::Decimal;

use super::engine::{Core, rd};
use super::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::settings::evm_profiles::LEDGER_QUOTE;

/// Что делает: курс котируемой монеты площадки к единице учёта.
/// Принимает: ядро, площадку, сумму в её монете (размер конверсии — по ней считается глубина; ≤ 0 — курс 1 только у
/// площадки в единице учёта). Возвращает: единиц учёта за одну монету площадки (1 — монета площадки и есть единица
/// учёта). Ошибки: не задана venue.quote_asset; «курс X→USDT неизвестен: причины».
pub async fn rate(core: &Core, venue: &VenueId, amount: Decimal) -> Result<Decimal, String> {
    let quote = super::settlement_market::ticker(core, venue)?;
    if quote == LEDGER_QUOTE {
        return Ok(Decimal::ONE);
    }
    let unknown = |why: String| format!("курс {quote}→{LEDGER_QUOTE} неизвестен: {why}");
    if amount <= Decimal::ZERO {
        return Err(unknown("нет суммы для конверсии".into()));
    }
    if !super::daily_venue::is_dex(core, &venue.0) {
        return Err(unknown(format!(
            "{} — не площадка DEX денежного круга",
            venue.0
        )));
    }
    let mut cex: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    cex.sort_by(|a, b| a.0.cmp(&b.0));
    let mut why = vec![];
    for c in &cex {
        match via(core, venue, c, amount).await {
            Ok(r) => return Ok(r),
            Err(e) => why.push(format!("{}: {e}", c.0)),
        }
    }
    if why.is_empty() {
        why.push("нет биржи денежного круга".into());
    }
    Err(unknown(why.join("; ")))
}

/// Что делает: курс через одну биржу денежного круга. Принимает: ядро, DEX, биржу, сумму. Возвращает: курс.
/// Ошибки: рынок круга не собран (Market::new), его валюта не единица учёта, конверсия не исполнима.
async fn via(
    core: &Core,
    dex: &VenueId,
    cex: &VenueId,
    amount: Decimal,
) -> Result<Decimal, String> {
    let m = super::settlement_market::Market::new(core, dex, cex)?;
    m.accounting()?;
    let c = super::settlement::sell_within(core, &m, amount).await?;
    if c.net_asset <= Decimal::ZERO {
        return Err("конверсия без объёма".into());
    }
    c.net_quote
        .checked_div(c.net_asset)
        .filter(|r| *r > Decimal::ZERO)
        .ok_or_else(|| "курс конверсии вне диапазона".into())
}

/// Что делает: сумма площадки в единице учёта. Принимает: ядро, площадку, сумму (может быть отрицательной — курс
/// берётся по модулю суммы). Возвращает: сумму × курс. Ошибки: как rate.
pub async fn to_ledger(core: &Core, venue: &VenueId, amount: Decimal) -> Result<Decimal, String> {
    if amount.is_zero() {
        return Ok(Decimal::ZERO);
    }
    Ok(amount * rate(core, venue, amount.abs()).await?)
}

/// Что делает: сумма денег нескольких площадок (каждая — в своей монете) в единице учёта.
/// Принимает: ядро, пары (площадка, сумма). Возвращает: сумму. Ошибки: как rate.
pub async fn sum(core: &Core, parts: &[(VenueId, Decimal)]) -> Result<Decimal, String> {
    let mut total = Decimal::ZERO;
    for (v, a) in parts {
        total += to_ledger(core, v, *a).await?;
    }
    Ok(total)
}

#[cfg(test)]
#[path = "ledger_rate_tests.rs"]
mod tests;
