//! Файл: core/fund_book_core.rs
//! Что делает: решение 577 — связь ядра с книгой денег сделки (gateway/fund_book.rs): чей вывод (ключ сделки, резерв
//! возвратов других сделок в монете площадки) и чьё зачисление на торговый («<сделка>:in»); повтор зачисления после
//! перезапуска не переводит второй раз (запись уже OnTradingAcc), «итог неизвестен» — не переводит вовсе.
//! Закрытие сделки или части снимает её записи (Done) — иначе «своё других» вечно занижает доступное (В16).
//! Кто вызывает: core/transfers.rs (withdraw_scope), core/transfer_credit.rs (credit_scope, credit_step),
//! core/fund_book_close.rs (close).
//! От чего зависит: cash_return_hold.rs (owner_of, held_except), gateway/fund_book*.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{DexAccountId, VenueId};
use crate::gateway::fund_book::{self, Key, Step};
use crate::gateway::fund_book_scope::Scope;

use super::cash_return_parts::Spot;
use super::engine::Core;

/// Владелец вывода: сделка (у части возврата — сделка-владелец перегона) и резерв возвратов ДРУГИХ сделок в валюте вывода
/// (решение 770; выводится монета сделки — резерва нет). Принимает: ядро, ID перевода, площадку, кошелёк, тикер. Ошибок нет.
pub fn withdraw_scope(
    core: &Core,
    deal: &str,
    from: &VenueId,
    acc: Option<&DexAccountId>,
    ticker: &str,
) -> Scope {
    let Some(owner) = super::cash_return_hold::owner_of(core, deal) else {
        let reserved = super::cash_return_hold::held_except(core, from, acc, ticker, Some(deal)).amount;
        return Scope { relay: deal.to_string(), reserved };
    };
    let spot = super::relay_owner::spot(&owner, deal, from);
    let reserved = super::cash_return_hold::held_beside(core, from, acc, ticker, Some((&owner, &spot))).amount;
    Scope { relay: part_key(&owner, spot.no), reserved }
}

/// Решение 770: владелец денег части в книге: первая часть — сделка, как раньше; с номером — «<сделка>#2»: две части в одной валюте на одной бирже книга не путает.
/// Ошибок нет.
fn part_key(deal: &str, no: Option<u32>) -> String {
    no.map_or_else(|| deal.to_string(), |n| format!("{deal}#{n}"))
}

/// Сделка и номер части по владельцу записи книги. Ошибок нет.
pub(super) fn owner(relay: &str) -> (&str, Option<u32>) {
    let numbered = relay.rsplit_once('#').and_then(|(deal, n)| Some((deal, Some(n.parse().ok()?))));
    numbered.unwrap_or((relay, None))
}

/// Владелец зачисления на торговый: «<сделка>:in». Принимает: сделку. Ошибок нет.
pub fn credit_scope(deal: &str) -> Scope {
    Scope { relay: format!("{deal}:in"), reserved: Decimal::ZERO }
}

/// Что сделано с зачислением ноги по книге (M13): Some(true) — уже на торговом (повтор после перезапуска не переводит),
/// Some(false) — итог неизвестен или операция идёт (не переводить, ждать сверки), None — записи нет, переводить.
/// Принимает: сделку, площадку, тикер на площадке, сумму. Ошибок нет: книга недоступна — Some(false).
pub fn credit_step(deal: &str, venue: &VenueId, ticker: &str, amount: Decimal) -> Option<bool> {
    let key = Key { relay: format!("{deal}:in"), venue: venue.0.clone(), ticker: ticker.into() };
    match fund_book::step(&key) {
        Err(_) => Some(false),
        Ok(Some(Step::OnTradingAcc { amount: a, .. })) if a >= amount => Some(true),
        Ok(Some(s)) if s.busy() => Some(false),
        Ok(_) => None,
    }
}

/// Решение 577 (P6): шаг части возврата по книге. Принимает: сделку, место части, тикер, сумму части. Возвращает:
/// Some(сумма) — деньги части на счёте вывода (не больше части): только вывод; None — записи нет (прежний путь).
/// Ошибка OutcomeUnknown: перевод или вывод части в работе или итог неизвестен — денег не двигать до сверки.
pub fn part_ready(
    deal: &str,
    spot: impl Into<Spot>,
    ticker: &str,
    cap: Decimal,
) -> Result<Option<Decimal>, super::op_error::OpError> {
    let spot = spot.into();
    let key = Key { relay: part_key(deal, spot.no), venue: spot.at.0.clone(), ticker: ticker.into() };
    let unknown = |why: String| super::op_error::OpError {
        code: Some(crate::gateway::errors::ErrorCode::OutcomeUnknown),
        ..super::op_error::OpError::from(why)
    };
    match fund_book::step(&key).map_err(unknown)? {
        Some(Step::OnWithdrawAcc { amount, .. }) if amount > Decimal::ZERO => Ok(Some(amount.min(cap))),
        Some(s) if s.busy() => Err(unknown(format!("деньги части {}: {} — ждёт сверки", key.id(), s.title()))),
        _ => Ok(None),
    }
}

/// Сохранение сделки (ledger::save): ушла из «идёт» — записи зачисления; часть вернулась или «Перегнано вручную» —
/// запись части. Принимает: сделку. Ошибок нет.
pub fn on_saved(d: &super::deal::Deal) {
    if !d.is_open() {
        close(&d.id, None, |_| true);
    }
    let parts = super::cash_return_parts::all(d);
    for p in parts.iter().filter(|p| p.finished()) {
        let spot = p.spot();
        // Решение 770: часть снимает запись своей валюты; валюта в части не названа — всё, кроме валют других незаконченных частей там же.
        let waits = |t: &str| parts.iter().any(|x| !x.finished() && x.venue() == &spot.at && x.cur() == Some(t));
        close(&part_key(&d.id, spot.no), Some(&spot.at), |t| p.cur().map_or_else(|| !waits(t), |c| c == t));
    }
}

/// Сделка или часть закрыта: записи с деньгами на счёте — Done. venue None — сделка ушла из «идёт» (продажа приняла
/// деньги, Closed, Halted, TakenOver, «Продано вручную»): закрываются записи зачисления «<сделка>:in»; Some(площадка) —
/// закрыта часть возврата на этой площадке (вернулась, «Перегнано вручную»): запись части. Часть «не вернулись»
/// (деньги ещё на счёте вывода) закрытие сделки НЕ трогает. Unknown не трогаем (ждёт сверки).
/// Принимает: ID сделки (у части с номером — part_key), площадку части, какие тикеры закрывать (решение 770). Возвращает: сколько закрыто. Ошибок нет.
pub fn close(deal: &str, venue: Option<&VenueId>, money: impl Fn(&str) -> bool) -> usize {
    let Ok(rows) = fund_book::all() else {
        return 0;
    };
    let leg = format!("{deal}:in");
    let mine = |k: &Key| match venue {
        None => k.relay == leg,
        Some(v) => k.relay == deal && k.venue == v.0,
    };
    let mut n = 0;
    for (k, s) in rows.into_iter().filter(|(k, _)| mine(k) && money(&k.ticker)) {
        if matches!(s.step, Step::OnTradingAcc { .. } | Step::OnWithdrawAcc { .. }) {
            let done = fund_book::set(&k, |cur| match cur {
                Some(Step::OnTradingAcc { .. } | Step::OnWithdrawAcc { .. }) => Some(Step::Done),
                _ => None,
            });
            n += usize::from(matches!(done, Ok(Some(_))));
        }
    }
    n
}
