//! Файл: core/sell_rest.rs
//! Что делает: решение 661 (живая DEOD-528, 23.12.2026) — себестоимость монет сделки и защита ОСТАТКА после частичной
//! продажи. Раньше остаток продавался по итогу всей сделки: проданная часть уже покрыла вложенное — и хвост уходил по дну
//! стакана (правило 417, «итог ≥ 0 — продаём здесь»). Теперь остаток (у сделки уже была продажа) судится по себе:
//! • cost — цена покупки одной монеты E = вложено / куплено, в единицах площадки, где монеты сейчас;
//! • ok — выручка остатка не ниже E × количество; loss — убыток самого остатка, %; over, line — тексты алерта;
//! • there — оценка хвоста, если увезти его на площадку покупки (только память: справочник сетей, налог).
//! Сделка без прежних продаж — правила прежние: ok всегда «да», loss — None.
//! Нет покупки («Вернуть боту») — себестоимости нет, остаток ведётся по-старому (известное ограничение, решение 661).
//! Единицы не известны — «нет данных»: остаток молча не продаётся, решает человек.
//! Кто вызывает: core/sell_split.rs, core/sell.rs, core/sell_here_ok.rs, core/sell_range_run.rs, core/relay.rs,
//! core/relay_here.rs, core/stuck.rs, core/remeasure.rs, core/manual.rs.
//! От чего зависит: credit_expect.rs (units), settlement_unit.rs (ratio), dirctx_venue.rs, withdraw_amount.rs,
//! costs_withdraw.rs, transfer_tax.rs, transfers.rs (network), relay_part.rs (qty), quote_unit.rs, deal.rs.
//! Настройки: нет своих (venue.networks_stale_s, cex_cex.untaxed_ok — через зависимости).

use rust_decimal::Decimal;

use crate::core::types::Direction;
use crate::notify::human as h;

use super::deal::Deal;
use super::engine::Core;
use super::size::Fail;

/// Себестоимость одной монеты сделки там, где она сейчас.
#[derive(Debug, Clone, PartialEq)]
pub enum Cost {
    /// Покупки у сделки нет («Вернуть боту») — правила прежние.
    NoBuy,
    /// Посчитать нельзя — причина.
    Unknown(String),
    /// Цена покупки монеты (валюта сети, с затратами покупки во «вложено»).
    Per(Decimal),
}

/// Убыток самого остатка.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Own {
    /// Процент от себестоимости остатка (плюс — убыток).
    Pct(Decimal),
    /// Себестоимость не известна.
    Unknown,
}

/// Что делает: цена покупки монеты E = вложено / куплено в единицах площадки deal.at (решение 561). Единицы —
/// подтверждённые (credit_expect::units), а пока снимок обновляется (закрылась другая сделка той же монеты) — последний
/// известный снимок (settlement_unit::ratio: только память). Принимает: ядро, сделку. Ошибок нет: причина — в Unknown.
pub fn cost(core: &Core, deal: &Deal) -> Cost {
    let Some(buy) = &deal.buy else {
        return Cost::NoBuy;
    };
    let (from, a) = (&deal.direction.buy_on, deal.held_asset());
    let got = if &deal.at == from {
        Ok(buy.filled_qty)
    } else {
        super::credit_expect::units(core, from, &deal.at, a)
            .or_else(|_| {
                let d = Direction {
                    asset: a.clone(),
                    buy_on: from.clone(),
                    sell_on: deal.at.clone(),
                    buy_cash: crate::core::types::Cash::Base,
                    sell_cash: crate::core::types::Cash::Base,
                };
                super::settlement_unit::ratio(core, &d)
            })
            .and_then(|r| r.to_sell(buy.filled_qty))
    };
    match got.map(|n| (n > Decimal::ZERO).then(|| deal.invested.checked_div(n))) {
        Ok(Some(Some(e))) => Cost::Per(e),
        Ok(_) => Cost::Unknown("количество покупки не известно".into()),
        Err(e) => Cost::Unknown(e),
    }
}

/// Остаток ли это: у сделки уже была продажа. Принимает: сделку. Ошибок нет.
pub fn is_rest(deal: &Deal) -> bool {
    !deal.sells.is_empty()
}

/// Что делает: можно ли продать q монет за v по правилу «итог ≥ 0» (проверяется рядом с ним). Принимает: ядро, сделку,
/// количество, выручку чистыми. Возвращает: не остаток или покупки нет — да; себестоимость не известна — нет; иначе
/// v ≥ E × q. Ошибок нет.
pub fn ok(core: &Core, deal: &Deal, q: Decimal, v: Decimal) -> bool {
    if !is_rest(deal) {
        return true;
    }
    match cost(core, deal) {
        Cost::NoBuy => true,
        Cost::Unknown(_) => false,
        Cost::Per(e) => v >= e * q,
    }
}

/// Что делает: убыток остатка на его себестоимости. Принимает: как ok. Возвращает: None — не остаток или покупки нет:
/// действует убыток всей сделки (Deal::loss_pct_if). Ошибок нет.
pub fn loss(core: &Core, deal: &Deal, q: Decimal, v: Decimal) -> Option<Own> {
    if !is_rest(deal) {
        return None;
    }
    match cost(core, deal) {
        Cost::NoBuy => None,
        Cost::Unknown(_) => Some(Own::Unknown),
        Cost::Per(e) => {
            let base = e * q;
            Some(Own::Pct(if base > Decimal::ZERO {
                (base - v) / base * Decimal::ONE_HUNDRED
            } else {
                Decimal::ZERO
            }))
        }
    }
}

/// Что делает: текст «порог на остатке не выполнен» для алерта (как stuck::over_max, но по остатку). Принимает: ядро,
/// сделку, выручку (None — котировки нет), порог %. Возвращает: None — текст прежний (не остаток, котировки нет).
/// Ошибок нет.
pub fn over(core: &Core, deal: &Deal, v: Option<Decimal>, max: Decimal) -> Option<String> {
    Some(match loss(core, deal, super::relay_part::qty(deal), v?)? {
        Own::Pct(l) => format!("остаток: {}", h::loss_vs_max(l, max, false)),
        Own::Unknown => "остаток: цена покупки не известна — сам не продаём".to_string(),
    })
}

/// Что делает: строка алерта об остатке — сколько он стоил, сколько дают здесь, и что выручка проданной части ждёт.
/// Принимает: ядро, сделку, выручку остатка здесь (None — котировки нет). Возвращает: None — не остаток. Ошибок нет.
pub fn line(core: &Core, deal: &Deal, v: Option<Decimal>) -> Option<String> {
    if !is_rest(deal) || deal.qty <= Decimal::ZERO {
        return None;
    }
    let sum = |x: Decimal| super::quote_unit::amount(core, &deal.at, x);
    // Под пределом части (решение 528) котировка — на его количество: себестоимость берётся за столько же.
    let q = super::relay_part::qty(deal);
    let on = if q < deal.qty {
        format!(" за {q}")
    } else {
        String::new()
    };
    let here = v.map_or("котировки нет".to_string(), sum);
    let base = match cost(core, deal) {
        Cost::NoBuy => return None,
        Cost::Unknown(e) => format!("цена покупки не известна ({e})"),
        Cost::Per(e) => {
            let base = e * q;
            let pct = v.filter(|_| base > Decimal::ZERO).map(|v| {
                let p = (v - base) / base * Decimal::ONE_HUNDRED;
                format!(" ({:+} %)", p.round_dp(1))
            });
            format!("цена покупки {}{}", sum(base), pct.unwrap_or_default())
        }
    };
    Some(format!(
        "Остаток {} {}: здесь{on} {here}, {base}. Выручка проданной части ждёт решения и на площадку покупки не возвращена.",
        deal.qty,
        deal.held_asset().ticker
    ))
}

/// Что делает: оценка хвоста, если увезти его отсюда на площадку покупки: (хвост − комиссия вывода) × (1 − налог) ×
/// цена. Только память. Принимает: ядро, сделку, хвост, цену монеты с запасом (граница отреза). Возвращает: None —
/// вывести хвост нельзя (вывод закрыт, меньше минимума, больше максимума). Ошибки: текст — данных нет.
pub fn there(
    core: &Core,
    deal: &Deal,
    tail: Decimal,
    price: Decimal,
) -> Result<Option<Decimal>, String> {
    let (from, a) = (&deal.at, deal.held_asset());
    let net = super::transfers::network(core, a, from)?;
    let info = super::dirctx_venue::network(core, from, a, &net)
        .ok_or_else(|| format!("{}: сети {net} нет в справочнике сетей", from.0))?;
    super::dirctx_venue::fresh(core, &info)?;
    if !info.withdraw_enabled {
        return Ok(None);
    }
    let (debit, wire) = match super::withdraw_amount::for_network(tail, Some(&info)) {
        Ok(Some(x)) => (x.debit, x.wire),
        Ok(None) => {
            let q = super::costs_withdraw::floor_precision(tail, Some(&info));
            (q, q)
        }
        Err(Fail::Stop(e)) => return Err(e),
        Err(_) => return Ok(None),
    };
    let max = info.withdraw_max.filter(|m| !m.is_zero());
    if info.withdraw_min.is_some_and(|m| wire < m) || max.is_some_and(|m| wire > m) {
        return Ok(None);
    }
    let fee = info
        .fee_for(debit)
        .ok_or_else(|| format!("{}: комиссия вывода не известна", from.0))?;
    let carry = super::transfer_tax::Carry::Deal;
    let tax = super::transfer_tax::pct(core, &deal.direction.buy_on, a, carry)?;
    let left = (debit - fee).max(Decimal::ZERO) * (Decimal::ONE - tax / Decimal::ONE_HUNDRED);
    Ok(Some(left * price))
}
