//! Файл: core/proceeds_ledger.rs
//! Что делает: выручка сделки и её части в монетах площадок. Решение 516 (шаг 4, часть 2 удаления денежного круга):
//! валюта сети — единица учёта своей сети, курса USDC↔USDT нет — выручка продажи идёт в Deal.proceeds как есть (add).
//! Решение 770: у сделки со снимком валют (Deal.cash) выручка — в D по K входа, и на каждую (площадка, валюта) — своя часть Deal.cash_parts:
//! сырая сумма и она же в D. K нет — сумма ждёт (unpriced): при закрытии K берётся ещё раз (reprice), нет и тогда — сделка остановлена.
//! Сырые суммы разных валют не складываются: cash — ошибка с их списком.
//! Старые части (выручка в монете, отличной от USDT, по курсу конверсии круга — решение арбитра 29.11.2026) у сделок
//! без снимка новыми продажами больше не пишутся; старые записи читаются как раньше: cash (выручка для возврата), ledger_of,
//! unit_of, has_unpriced. Старая сумма, ждавшая курса (CashPart.unpriced), курса больше не получит — закрытие такой
//! сделки итогом вслепую не идёт (price_pending → ошибка, ledger.rs → Halted с причиной, решение за человеком).
//! Кто вызывает: fills.rs (trade), manual_halted.rs (sold_manually), ledger.rs (finish_paused), cash_return_deal.rs,
//! cash_return_split.rs, report/deal_replay.rs.
//! От чего зависит: deal.rs, deal_cash.rs.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::deal::Deal;
use super::deal_cash;
use super::engine::Core;
use super::types::{Cash, VenueId};

/// Знаков после запятой, дальше которых разница сумм — округление перевода по K.
const DUST_DP: u32 = 12;

/// Выручка сделки на одной площадке в одной валюте.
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
    /// Решение 770: сколько выручки ушло другой сделке («Вернуть боту», carry), вместе с её долей комиссии. В raw этого уже нет.
    #[serde(default, skip_serializing_if = "Decimal::is_zero")]
    pub gone: Decimal,
}

/// Что делает: учесть выручку продажи `raw` (в валюте пары `cash` этой площадки). У сделки без снимка валют — как есть: валюта площадки и есть
/// единица учёта её сети. Принимает: ядро (память K), сделку, площадку, валюту пары, сумму. Ошибок нет: K нет — сумма ждёт в части.
pub async fn add(core: &Core, deal: &mut Deal, venue: &VenueId, cash: &Cash, raw: Decimal) {
    deal_cash::learn(core, deal, venue);
    let Some(c) = &deal.cash else {
        match deal_cash::value(deal, venue, cash, raw) {
            Ok(x) => deal.proceeds += x,
            Err(no) => deal_cash::unvalued(deal, format!("выручка {} {}, {no}", raw.normalize(), no.cur)),
        }
        return;
    };
    // «Продано вручную» с нулём: денег нет — нет и части.
    if raw.is_zero() {
        return;
    }
    let quote = c.name(venue, cash).map_or_else(|_| super::quote_unit::of(core, venue), str::to_string);
    let got = c.to_unit(venue, &quote, raw);
    let at = deal.cash_parts.iter().position(|p| &p.venue == venue && p.quote == quote).unwrap_or_else(|| {
        let zero = Decimal::ZERO;
        deal.cash_parts.push(CashPart { venue: venue.clone(), quote, raw: zero, ledger: zero, unpriced: zero, gone: zero });
        deal.cash_parts.len() - 1
    });
    let part = &mut deal.cash_parts[at];
    part.raw += raw;
    match got {
        Ok(x) => {
            part.ledger += x;
            deal.proceeds += x;
        }
        Err(_) => part.unpriced += raw,
    }
}

/// Что делает: суммы, ждавшие K, — ещё раз по снимку сделки: K валюты мог появиться после продажи. Снимка нет — ничего. Принимает: ядро, сделку.
/// Ошибок нет: K нет и сейчас — сумма ждёт дальше (price_pending).
pub fn reprice(core: &Core, deal: &mut Deal) {
    if deal.cash.is_none() || !has_unpriced(deal) {
        return;
    }
    let venues: Vec<VenueId> = deal.cash_parts.iter().filter(|p| p.unpriced > Decimal::ZERO).map(|p| p.venue.clone()).collect();
    let buy = (deal.direction.buy_on.clone(), deal.direction.buy_cash.clone());
    venues.iter().chain([&buy.0]).for_each(|v| deal_cash::learn(core, deal, v));
    let Some(c) = deal.cash.as_mut() else { return };
    let owed = c.name(&buy.0, &buy.1).and_then(|cur| c.to_unit(&buy.0, cur, c.unpriced));
    if let Ok(x) = owed {
        deal.invested += x;
        c.unpriced = Decimal::ZERO;
    }
    for p in deal.cash_parts.iter_mut().filter(|p| p.unpriced > Decimal::ZERO) {
        if let Ok(x) = c.to_unit(&p.venue, &p.quote, p.unpriced) {
            p.ledger += x;
            p.unpriced = Decimal::ZERO;
            deal.proceeds += x;
        }
    }
}

/// Что делает: старые суммы, ждавшие курса USDC↔USDT (запись до решения 516), — курса нет, оценки нет. Принимает:
/// сделку. Возвращает: Ok — ждущих нет. Ошибки: текст по каждой площадке (сумма остаётся ждать решения человека).
pub fn price_pending(deal: &Deal) -> Result<(), String> {
    let bought = deal.cash.as_ref().filter(|c| c.unpriced > Decimal::ZERO);
    let bought = bought.map(|c| format!("куплено на {} {}: нет K для {}", c.unpriced.normalize(), c.buy, c.buy));
    let why: Vec<String> = deal
        .cash_parts
        .iter()
        .filter(|p| p.unpriced > Decimal::ZERO)
        .map(|p| {
            if deal.cash.is_some() {
                return format!("{} {} на {}: нет K для {}", p.unpriced.normalize(), p.quote, p.venue.0, p.quote);
            }
            format!(
                "{} {} на {}: курса USDC↔USDT нет (решение 516)",
                p.unpriced.normalize(),
                p.quote,
                p.venue.0
            )
        })
        .chain(bought)
        .collect();
    if why.is_empty() {
        Ok(())
    } else {
        Err(why.join("; "))
    }
}

/// Что делает: есть ли выручка (решение 770: или вложенное), ждущая курса. Принимает: сделку. Ошибок нет.
pub fn has_unpriced(deal: &Deal) -> bool {
    deal.cash_parts.iter().any(|p| p.unpriced > Decimal::ZERO) || deal.cash.as_ref().is_some_and(|c| c.unpriced > Decimal::ZERO)
}

/// Решение 770: сделка со снимком валют, чья сумма ждёт K, — итог её неизвестен: остановленная в итог дня и просадку не входит. Ошибок нет.
pub fn waits_k(deal: &Deal) -> bool {
    deal.cash.is_some() && has_unpriced(deal)
}

/// Что делает: «Вернуть боту» — суммы прежней сделки, ждущие K, переходят новой той же долей, что и вложенное: переведёт и вернёт их она. Принимает:
/// прежнюю сделку, новую (со снимком валют прежней), долю. Комиссию прежней продажи, взятую этой же валютой, биржа уже удержала — переходит то, что лежит на счёте.
/// Ошибок нет: ждущих сумм нет — ничего не меняется.
pub fn carry(old: &mut Deal, new: &mut Deal, share: Decimal) {
    if !waits_k(old) {
        return;
    }
    if let (Some(a), Some(b)) = (old.cash.as_mut(), new.cash.as_mut()) {
        b.unpriced = a.unpriced * share;
        a.unpriced -= b.unpriced;
    }
    for p in old.cash_parts.iter_mut().filter(|p| !p.unpriced.is_zero()) {
        let x = p.unpriced * share;
        p.unpriced -= x;
        let fee: Decimal = old.sells.iter().filter(|r| r.request.venue == p.venue).map(|r| r.fee_in(&p.quote)).sum();
        // Доля комиссии — от всей выручки, а не от остатка: перенос бывает не один.
        let part = x.checked_div(p.raw + p.gone).unwrap_or_default();
        p.raw -= x;
        p.gone += x;
        let x = (x - fee * part).max(Decimal::ZERO);
        if !x.is_zero() {
            new.cash_parts.push(CashPart { venue: p.venue.clone(), quote: p.quote.clone(), raw: x, ledger: Decimal::ZERO, unpriced: x, gone: Decimal::ZERO });
            new.note(format!("От прежней сделки: выручка {} {} на {} ждёт K", x.normalize(), p.quote, p.venue.0));
        }
    }
    old.cash_parts.retain(|p| !p.raw.is_zero() || !p.gone.is_zero());
}

/// Что делает: выручка сделки в монетах площадок (для возврата): proceeds без USDT-оценок частей плюс их сырые суммы.
/// У сделки без частей (BSC) — proceeds. Принимает: сделку. Ошибки: выручка в разных валютах — одной суммой её не назвать (решение 770);
/// у сделки без снимка валют ошибки не бывает.
pub fn cash(deal: &Deal) -> Result<Decimal, String> {
    if let Some(c) = &deal.cash {
        // Выручка без части — продажи до появления снимка (deal_cash::learn): она в валюте сети.
        // Перевод делит на K: последние знаки 28-значного числа — не деньги (критик П8.1, М5).
        let rest = (deal.proceeds - deal.cash_parts.iter().map(|p| p.ledger).sum::<Decimal>()).round_dp(DUST_DP);
        let mut curs: Vec<&str> = deal.cash_parts.iter().filter(|p| p.gone.is_zero() || !p.raw.is_zero()).map(|p| p.quote.as_str()).collect();
        curs.extend((!rest.is_zero()).then_some(c.unit.as_str()));
        if curs.iter().any(|x| *x != curs[0]) {
            let mut all: Vec<String> = deal.cash_parts.iter().map(|p| format!("{} {} на {}", p.raw.normalize(), p.quote, p.venue.0)).collect();
            all.extend((!rest.is_zero()).then(|| format!("{} {}", rest.normalize(), c.unit)));
            return Err(format!("выручка в разных валютах: {}", all.join(", ")));
        }
    }
    Ok(deal
        .cash_parts
        .iter()
        .fold(deal.proceeds, |s, p| s - p.ledger + p.raw))
}

/// Что делает: USDT, записанные в итог за `amount` валюты `cur` площадки `venue` (по средней оценке её части). Площадки без
/// части (единица учёта) — amount. Принимает: сделку, площадку, валюту (None — единственная на площадке), сумму. Возвращает: None — у части нет
/// оценённой суммы. Ошибок нет.
pub fn ledger_of(deal: &Deal, venue: &VenueId, cur: Option<&str>, amount: Decimal) -> Option<Decimal> {
    let Some(p) = deal.cash_parts.iter().find(|p| &p.venue == venue && cur.is_none_or(|c| c == p.quote)) else {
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
/// 770). Принимает: ядро, сделку, место части. Ошибок нет.
pub fn unit_in(core: &super::engine::Core, deal: &Deal, spot: impl Into<super::cash_return_parts::Spot>) -> String {
    let spot = spot.into();
    if let Some(cur) = super::cash_return_parts::part(deal, &spot).and_then(|p| p.cur()) {
        return cur.to_string();
    }
    let venue = &spot.at;
    if deal.cash_parts.is_empty() {
        return super::net_cash::label_deal(core, deal, venue);
    }
    unit_of(deal, venue)
}

#[cfg(test)]
#[path = "proceeds_ledger_tests.rs"]
mod tests;
