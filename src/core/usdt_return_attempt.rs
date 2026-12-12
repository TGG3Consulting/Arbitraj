//! Файл: core/usdt_return_attempt.rs
//! Что делает: одна попытка возврата выручки USDT закрытой сделки (решение 163; продолжение usdt_return_retry.rs —
//! размер файла): кошелёк DEX — сделки. Плюс состояние «ждёт повтора» части из учёта, захват попытки (вторая задача по
//! той же части не пройдёт), строка в хронологию и журнал.
//! Решение 227 (живой случай JCT: повтор с суммой «свободные, не больше всей выручки сделки» отправил 387.56 USDT с
//! кошелька w7 — 342.29 выручки этой части и 45.28 оборотных денег другого направления): сумма попытки — РОВНО сумма
//! части (её выручка минус комиссия), никогда не больше; свободно меньше части — попытка не отправляет ничего
//! (ошибка «свободно меньше части», вывод точно не ушёл): дальше повтор или «USDT не вернулись» по решению 163.
//! Допуск (решение 227, допуск; Тигран 08.11): свободно меньше части не больше чем на usdt.return_tolerance_usd —
//! уходит свободный остаток, в хронологию «отправлено X вместо Y …». Это единственная проверка «свободно ≥ части» на
//! пути повтора и «Перегнать» (обе идут через attempt).
//! Решение 249, дополнение 10.11 (п. 4): каждая попытка перепроверяет правило биржа ↔ биржа (правило могли поменять
//! между попытками; usdt_return_deal::return_block) — запрещено: ничего не отправляет, ошибка «запрещено правилом: …».
//! Кто вызывает: core/usdt_return_retry.rs (повторы), core/manual_usdt.rs («Перегнать»).
//! От чего зависит: usdt_return.rs (relay_try, usdt), limits.rs (free_now), usdt_hold.rs (резерв других, решение 405),
//! dex_account.rs, ledger.rs, deal.rs, fund_book_core.rs (решение 518: повтор с шага книги).
//! Настройки: venue.quote_asset (через usdt_return.rs), usdt.return_tolerance_usd (площадка, где лежат USDT;
//! необязательная: не задана — строго, как до допуска).

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::{Core, lk};
use super::op_error::OpError;
use super::usdt_return_state::UsdtReturn;

/// Одна попытка возврата части: сумма — ровно сумма части (cap, решение 227), не свободный баланс; при нехватке в
/// пределах допуска — свободный остаток (меньше части, строка в хронологию); кошелёк DEX — сделки. Принимает: ядро,
/// сделку, сумму части, откуда/куда, метку попытки (к ID вывода). Возвращает: (запрошено к выводу, итог перегона —
/// решение 236: ушло, зачислено, газ). Ошибки: сделки нет, запрещено правилом биржа ↔ биржа (решение 249), кошелька нет,
/// баланс не получен, свободно меньше части (чужие USDT не трогаем), перегон не состоялся (OpError).
pub async fn attempt(
    core: &Core,
    deal: &str,
    cap: Decimal,
    (from, to): (&VenueId, &VenueId),
    tag: &str,
) -> Result<(Decimal, super::deal_return_cost::Relayed), OpError> {
    let d = lk(&core.inner.deals)
        .get(deal)
        .cloned()
        .ok_or_else(|| OpError::from(format!("сделки {deal} нет в учёте")))?;
    if let Some(result) = super::usdt_return_circle::prior(core, deal, (from, to)).await? {
        return Ok((cap, result));
    }
    // Решение 249, дополнение 10.11 (п. 4): правило перепроверяется на каждой попытке — запрещённое не отправляется.
    if let Some(w) = super::usdt_return_deal::return_block(core, &d, from, to) {
        return Err(OpError::from(format!("{RULE}{w}")));
    }
    let acc = super::dex_account::of(core, &d)?;
    // Решение арбитра 29.11.2026: выручка в монете DEX, не единице учёта, — путём возврата денежного круга; повтор
    // продолжает сохранённое поручение пути (вывод второй раз не уходит), сумма — ровно часть (usdt_return_circle.rs).
    if super::usdt_return_circle::applies(core, from, to) {
        let r = Box::pin(super::usdt_return_circle::relay(
            core,
            &d,
            (from, to),
            acc.as_ref(),
            cap,
        ))
        .await?;
        return Ok((cap, r));
    }
    let usdt = super::usdt_return::route_asset(core, from, to)?;
    // Keep the other deal reservations even when our own withdrawal is already staged.
    let others = super::usdt_hold::held_except(core, from, acc.as_ref(), Some(&d.id));
    // Решение 518 (P6): повтор с шага книги — деньги этой части уже на счёте вывода (OnWithdrawAcc): только вывод, ровно
    // своя сумма, свободный баланс не читается (чужие на счёте не засчитываются); шаг в работе или неизвестен — стоп.
    let amount = match super::fund_book_core::part_ready(&d.id, from, &usdt.ticker, cap)? {
        Some(own) => own,
        None => {
            let free = super::limits::free_now(core, from, acc.as_ref(), &usdt.ticker)
                .await
                .map_err(|e| OpError::from(format!("{}: свободные {}: {e}", from.0, usdt.ticker)))?;
            let free = super::usdt_hold::spendable(free, &others);
            amount_for(core, from, free, cap).map_err(|e| {
                OpError::from(format!(
                    "перегон выручки сделки {deal} {cap} {} с {} на {}: {e}{}",
                    usdt.ticker,
                    crate::notify::human::venue(&from.0),
                    crate::notify::human::venue(&to.0),
                    super::usdt_hold::suffix(&others, &usdt.ticker)
                ))
            })?
        }
    };
    let id = format!("{deal}{tag}");
    let r = super::usdt_return::relay_try(core, &id, from, to, acc.as_ref(), amount).await?;
    if amount < cap {
        // Аудит Base/Ethereum: монета маршрута возврата (route_asset), а не всегда USDT.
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

/// Решение 249, дополнение 10.11 (п. 4): возврат части запрещён правилом биржа ↔ биржа (usdt_return_deal::return_block)
/// — проверка повторов перед попыткой (usdt_return_retry.rs). Принимает: ядро, сделку, откуда, куда. Возвращает:
/// причину «запрещено правилом: …» или None (сделки нет — None, дальше решает попытка). Ошибок нет.
pub(super) fn rule_block(core: &Core, deal: &str, from: &VenueId, to: &VenueId) -> Option<String> {
    let d = lk(&core.inner.deals)
        .get(super::usdt_return_parts::parse(deal).0)
        .cloned()?;
    super::usdt_return_deal::return_block(core, &d, from, to).map(|w| format!("{RULE}{w}"))
}

/// Допуск нехватки возврата части на площадке (usdt.return_tolerance_usd, область — площадка, где лежат USDT).
/// Возвращает: None — не задан (строго). Ошибок нет.
pub fn tolerance(core: &Core, from: &VenueId) -> Option<Decimal> {
    let at = At {
        venue: Some(&from.0),
        coin: None,
    };
    let s = &core.inner.deps.settings;
    s.decimal("usdt.return_tolerance_usd", at).ok()
}

/// Сумма попытки части с допуском площадки (usdt_return_parts::send_amount + tolerance). Принимает: ядро, площадку
/// части, свободно там, сумму части. Возвращает: сумму к отправке (≤ части). Ошибки: как send_amount.
pub fn amount_for(
    core: &Core,
    from: &VenueId,
    free: Decimal,
    cap: Decimal,
) -> Result<Decimal, String> {
    super::usdt_return_parts::send_amount(free, cap, tolerance(core, from))
}

/// Состояние части «ждёт повтора» (решение 227: часть — по площадке): (сумма части, откуда, куда, сделано повторов,
/// причина последнего сбоя). None — сделки или части нет, или состояние другое.
pub(super) fn retrying(
    core: &Core,
    deal: &str,
    at: &VenueId,
) -> Option<(Decimal, VenueId, VenueId, u64, String)> {
    let deals = lk(&core.inner.deals);
    match super::usdt_return_parts::get(deals.get(deal)?, Some(at))?.clone() {
        UsdtReturn::Retrying {
            amount,
            from,
            to,
            tries,
            why,
        } => Some((amount, from, to, tries, why)),
        _ => None,
    }
}

/// Захват попытки части: «ждёт повтора» с тем же счётом → «идёт» (в учёте). Возвращает: true — захвачено. Ошибок нет.
pub(super) async fn claim(core: &Core, deal: &str, at: &VenueId, tries: u64) -> bool {
    let d = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return false;
        };
        let Some(UsdtReturn::Retrying {
            amount,
            from,
            to,
            tries: t,
            ..
        }) = super::usdt_return_parts::get(d, Some(at)).cloned()
        else {
            return false;
        };
        if t != tries {
            return false;
        }
        // Решение 405 (ревью 6, Н1): новая попытка — записи «вывод принят» прошлых попыток этой площадки снять.
        super::usdt_accepted::new_attempt(d, &from);
        super::usdt_return_parts::put(d, UsdtReturn::Pending { amount, from, to });
        d.clone()
    };
    super::ledger::save(core, &d).await;
    true
}

/// Строка в хронологию сделки (и сохранить). Ошибок нет: сделки нет — ничего.
pub(super) async fn note(core: &Core, deal: &str, text: &str) {
    let d = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return;
        };
        d.note(text.to_string());
        d.clone()
    };
    super::ledger::save(core, &d).await;
    log(core, Level::Warn, &d.at, format!("Сделка {deal}: {text}")).await;
}

/// Запись журнала core.usdt_return. Ошибок нет.
pub(super) async fn log(core: &Core, level: Level, venue: &VenueId, text: String) {
    core.inner
        .deps
        .log(level, "core.usdt_return", Some(&venue.0), text, None)
        .await;
}
