//! Файл: core/cash_return_attempt.rs
//! Что делает: одна попытка возврата выручки USDT закрытой сделки (решение 163; продолжение cash_return_retry.rs —
//! размер файла): кошелёк DEX — сделки. Плюс состояние «ждёт повтора» части из учёта, захват попытки (вторая задача по
//! той же части не пройдёт), строка в хронологию и журнал.
//! Решение 227 (живой случай JCT: повтор «всё свободное» отправил 387.56 USDT — 342.29 своей части и 45.28 чужих
//! оборотных): сумма попытки — РОВНО сумма части; свободно меньше — ничего не отправляется (вывод точно не ушёл): дальше
//! повтор или «USDT не вернулись» (решение 163). Допуск (Тигран 08.11): меньше не больше чем на
//! usdt.return_tolerance_usd — уходит свободный остаток, в хронологию «отправлено X вместо Y …».
//! Решение 249, дополнение 10.11 (п. 4): каждая попытка перепроверяет правило биржа ↔ биржа (return_block).
//! Решение 587: часть с вводом человека — сначала запись сделки в базе, деньги должны быть видны (manual_own/human_hold.rs).
//! Решение 731: вывод закрыт биржей до известного срока — попытка ждёт его конца («Перегнать» человека; повтор ждёт ещё до захвата).
//! Решение 770: уходит валюта части; деньги другой части той же сделки — чужие (cash_return_hold.rs held_beside).
//! Кто вызывает: core/cash_return_retry.rs (повторы), core/manual_cash.rs («Перегнать»).
//! От чего зависит: cash_return.rs (relay_try), limits.rs, cash_return_hold.rs (резерв других), dex_account.rs, ledger.rs,
//! fund_book_core.rs (решение 577: повтор с шага книги). Настройки: venue.quote_asset (через cash_return.rs),
//! usdt.return_tolerance_usd (площадка, где лежат USDT; не задана — строго).

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::cash_return::Who;
use super::cash_return_parts::{Spot, part};
use super::cash_return_state::{Label, UsdtReturn};
use super::engine::{Core, lk};
use super::manual_own::human_hold;
use super::op_error::OpError;

/// Одна попытка возврата части: ровно сумма части (cap), при нехватке в пределах допуска — свободный остаток; кошелёк DEX —
/// сделки. Принимает: ядро, сделку, сумму части, откуда/куда, метку попытки (к ID вывода), кто просит. Возвращает: (запрошено к выводу,
/// итог перегона — решение 236). Ошибки: сделки нет, запрещено правилом (решение 249), кошелька нет, баланс не получен,
/// свободно меньше части (чужие USDT не трогаем), запись в базу не удалась (решение 587), перегон не состоялся.
pub async fn attempt(
    core: &Core,
    deal: &str,
    cap: Decimal,
    (spot, to): (impl Into<Spot>, &VenueId),
    tag: &str,
    who: Who,
) -> Result<(Decimal, super::deal_return_cost::Relayed), OpError> {
    let spot = spot.into();
    let way = (&spot, to);
    super::withdraw_closed_cash::opened(core, &way.0.at, &format!("Возврат USDT сделки {deal}")).await;
    // Решение 770: задача оборвалась посреди попытки — часть «не вернулись, мог уйти»: такой же вывод другой части ждёт решения о ней, а не вечно. У сделки без снимка
    // валют никто не ждёт — прежний путь.
    let listed = lk(&core.inner.deals).get(deal).is_some_and(|d| d.cash.is_some());
    let mut guard = super::cash_return_job::Guard::new(core, deal, cap, way.0);
    guard.done = !listed;
    let res = human_hold::watched(core, deal, way.0, Box::pin(send(core, deal, cap, way, tag, who))).await;
    guard.done = true;
    res
}

/// Тело attempt (параметры, итог и ошибки — те же).
async fn send(
    core: &Core,
    deal: &str,
    cap: Decimal,
    (spot, to): (&Spot, &VenueId),
    tag: &str,
    who: Who,
) -> Result<(Decimal, super::deal_return_cost::Relayed), OpError> {
    let from = &spot.at;
    let d = lk(&core.inner.deals)
        .get(deal)
        .cloned()
        .ok_or_else(|| OpError::from(format!("сделки {deal} нет в учёте")))?;
    // Решение 249, дополнение 10.11 (п. 4): запрещённое правилом не отправляется.
    if let Some(w) = super::cash_return_deal::return_block(core, &d, from, to) {
        return Err(OpError::from(format!("{RULE}{w}")));
    }
    let acc = super::dex_account::of(core, &d)?;
    // Решения 533, 770: деньги сделки биржа ↔ биржа — по сети сделки (cex_net::of_deal).
    let own = super::cex_net::Own::Coin(super::cex_net::of_deal(&core.inner.deps.settings, &d));
    // Решение 770: едет валюта части, а не основная валюта биржи.
    let cur = super::cash_return_drift::own(core, &d, (from, to), part(&d, spot).and_then(UsdtReturn::cur));
    let usdt = super::cash_return::route_in(core, from, to, own, cur.as_deref())?;
    let others = super::cash_return_hold::held_beside(core, from, acc.as_ref(), &usdt.ticker, Some((&d.id, spot)));
    // Решение 577 (P6): повтор с шага книги — деньги этой части уже на счёте вывода (OnWithdrawAcc): только вывод, ровно
    // своя сумма, свободный баланс не читается (чужие на счёте не засчитываются); шаг в работе или неизвестен — стоп.
    let amount = match super::fund_book_core::part_ready(&d.id, spot, &usdt.ticker, cap)? {
        Some(own) => own,
        None => {
            let free = super::limits::free_now(core, from, acc.as_ref(), &super::cash_return::purse(core, from, &usdt))
                .await
                .map_err(|e| OpError::from(format!("{}: свободные {}: {e}", from.0, usdt.ticker)))?;
            let free = super::cash_return_hold::spendable(free, &others);
            amount_for(core, from, free, cap).map_err(|e| {
                OpError::from(format!(
                    "перегон выручки сделки {deal} {cap} {} с {} на {}: {e}{}",
                    usdt.ticker,
                    crate::notify::human::venue(&from.0),
                    crate::notify::human::venue(&to.0),
                    super::cash_return_hold::suffix(&others, &usdt.ticker)
                ))
            })?
        }
    };
    // Решение 770: основную валюту биржи сменили, пока ждали вывода или баланса, — ушла бы другая.
    if let Some(why) = Box::pin(super::cash_return_drift::verdict(core, deal, spot)).await.refusal() {
        return Err(OpError::from(why));
    }
    let id = super::relay_owner::relay_id(deal, spot.no, tag);
    let cargo = super::cash_return::Cargo { own, cur: cur.as_deref() };
    let r = super::cash_return::relay_try(core, &id, from, to, acc.as_ref(), amount, cargo, who).await?;
    if amount < cap {
        let t = format!(
            "отправлено {amount} вместо {cap}: на площадке меньше на {} {} — в пределах допуска usdt.return_tolerance_usd",
            cap - amount,
            usdt.ticker
        );
        note(core, deal, &t).await;
    }
    Ok((amount, r))
}

/// Начало причины «запрещено правилом» (решение 249, дополнение 10.11, п. 4) — хронология и страховка.
pub const RULE: &str = "запрещено правилом: ";

/// Решение 249 (п. 4): запрещён ли возврат части правилом биржа ↔ биржа — проверка повторов перед попыткой. Принимает:
/// ядро, сделку, откуда, куда. Возвращает: причину «запрещено правилом: …» или None (сделки нет — None). Ошибок нет.
pub(super) fn rule_block(core: &Core, deal: &str, from: &VenueId, to: &VenueId) -> Option<String> {
    let d = lk(&core.inner.deals)
        .get(super::cash_return_parts::parse(deal).0)
        .cloned()?;
    super::cash_return_deal::return_block(core, &d, from, to).map(|w| format!("{RULE}{w}"))
}

/// Допуск нехватки части (usdt.return_tolerance_usd площадки, где лежат USDT): None — не задан (строго). Ошибок нет.
pub fn tolerance(core: &Core, from: &VenueId) -> Option<Decimal> {
    let at = At {
        venue: Some(&from.0),
        coin: None,
    };
    let s = &core.inner.deps.settings;
    s.decimal("usdt.return_tolerance_usd", at).ok()
}

/// Сумма попытки части с допуском площадки: не больше части. Ошибки: как cash_return_parts::send_amount.
pub fn amount_for(
    core: &Core,
    from: &VenueId,
    free: Decimal,
    cap: Decimal,
) -> Result<Decimal, String> {
    super::cash_return_parts::send_amount(free, cap, tolerance(core, from))
}

/// Часть «ждёт повтора»: (сумма, место, куда, сделано повторов, причина сбоя). None — части нет или состояние другое.
pub(super) fn retrying(
    core: &Core,
    deal: &str,
    spot: &Spot,
) -> Option<(Decimal, Spot, VenueId, u64, String)> {
    let deals = lk(&core.inner.deals);
    let p = part(deals.get(deal)?, spot)?;
    let Label::Waits { amount, to, tries, why, .. } = p.label() else {
        return None;
    };
    Some((amount, p.spot(), to.clone(), tries, why.to_string()))
}

/// Валюта, в которой часть ехала сама, — для текстов. None — основной валютой биржи. Ошибок нет.
pub(super) fn named(core: &Core, deal: &str, spot: &Spot, to: &VenueId) -> Option<String> {
    let d = lk(&core.inner.deals).get(deal).cloned()?;
    super::cash_return_drift::own(core, &d, (&spot.at, to), part(&d, spot).and_then(UsdtReturn::cur))
}

/// Захват попытки части: «ждёт повтора» с тем же счётом → «идёт» (в учёте). Возвращает: true — захвачено. Решение 770: у сделки со снимком валют база запись не
/// приняла — часть снова «ждёт повтора», вывода не будет: в базе он значился бы непрошеным, и после перезапуска ушёл бы второй. Ошибок нет.
pub(super) async fn claim(core: &Core, deal: &str, spot: &Spot, tries: u64) -> bool {
    let back = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return false;
        };
        let Some(Label::Waits { amount, to, tries: t, .. }) = part(d, spot).map(UsdtReturn::label) else {
            return false;
        };
        if t != tries {
            return false;
        }
        let state = UsdtReturn::start(amount, spot, to.clone(), None);
        // Решение 405 (ревью 6, Н1): новая попытка — записи «вывод принят» прошлых попыток этой площадки снять.
        let had = part(d, spot).cloned().filter(|_| d.cash.is_some());
        super::cash_accepted::new_attempt(d, spot);
        super::cash_return_parts::put(d, state);
        had
    };
    let refused = super::ledger::save_now(core, deal).await;
    if let (Some(_), Some(had)) = (refused, back) {
        if let Some(d) = lk(&core.inner.deals).get_mut(deal)
            && part(d, spot).is_some_and(|p| p.moving().is_some())
        {
            super::cash_return_parts::put(d, had);
        }
        return false;
    }
    true
}

/// Строка в хронологию сделки (и сохранить). Ошибок нет.
pub(super) async fn note(core: &Core, deal: &str, text: &str) {
    let at = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return;
        };
        d.note(text.to_string());
        d.at.clone()
    };
    super::ledger::save_now(core, deal).await;
    log(core, Level::Warn, &at, format!("Сделка {deal}: {text}")).await;
}

/// Запись журнала core.usdt_return. Ошибок нет.
pub(super) async fn log(core: &Core, level: Level, venue: &VenueId, text: String) {
    core.inner
        .deps
        .log(level, "core.usdt_return", Some(&venue.0), text, None)
        .await;
}
