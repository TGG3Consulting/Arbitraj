//! Файл: venues/bsc_dex/quote/bound_gas.rs
//! Что делает: решение 602 (t159 рев.1, Р4 критики) — (1) белый список пулов доказанного верха прибыли (white): выход
//! обмена не убывает и вогнут по входу, вторая доля не лучше одной; (2) наименьший газ одного обмена пула монеты (low)
//! — его ядро вычитает в усиленном отсеве (core/sieve_more.rs): любой маршрут проходит хотя бы один пул монеты.
//! Белый список: V2, V3, Algebra, Solidly волатильный — исходник вида (Variant::Base), без крючка; Camelot V2 и
//! направленная комиссия Solidly — нет. Прочее — метод не действует.
//! Газ — 0 (не вычитается), когда низ не доказан: пул монеты не из списка; форк V2 (финальная котировка берёт газ из
//! симуляции — quote/v2_fallback.rs, он может быть меньше замера); пул без замера газа; монета — обёртка газовой монеты
//! (затрату в ней ядро считает по цене сделки, core/convert.rs to_usdt); цена газа ещё не известна.
//! Считается на каждый запрос, вне памяти верха: смена замера газа видна сразу.
//! Кто вызывает: quote/bound.rs (rate_bound), quote/bound_tangent.rs (white), venues/bsc_dex/frozen_upper.rs.
//! От чего зависит: pools/registry.rs, check/state.rs, quote/gas.rs (known), core/types.
//! Настройки: dex.native_wrapped, venue.quote_asset [площадка DEX].

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{Asset, PoolKind, PoolState};

use crate::gateway::rate_bound::kinds_of;

use super::super::num;
use super::super::parts::Parts;
use super::super::pools::families::Proto;
use super::super::pools::family_variant::Variant;
use super::super::pools::registry::Entry;

/// Что делает: пул из белого списка (см. шапку). Принимает: запись. Ошибок нет.
pub fn white(e: &Entry) -> bool {
    let hook = e.pool.hooks.as_ref().is_some_and(|h| !h.address.is_zero());
    if hook || e.family.variant != Variant::Base {
        return false;
    }
    match (&e.pool.state, e.pool.kind) {
        (PoolState::V2 { .. }, PoolKind::V2) | (PoolState::V3 { .. }, PoolKind::V3) => true,
        (PoolState::Algebra { .. }, _) => true,
        (PoolState::Solidly { stable, fee1, .. }, _) => {
            !stable && fee1.is_none() && e.family.proto != Proto::CamelotV2
        }
        _ => false,
    }
}

/// Газ пула в котировке — всегда замер пробы (не симуляция финальной котировки, см. шапку). Ошибок нет.
pub fn measured(e: &Entry) -> bool {
    white(e) && !(matches!(e.pool.state, PoolState::V2 { .. }) && e.family.fork)
}

/// Что делает: наименьший газ обмена среди пулов, монет газа. Принимает: газ каждого пула монеты (None — низ не
/// доказан или замера нет), цену газа, wei. Возвращает: 0 — пулов нет, хоть один без газа или число не помещается.
/// Ошибок нет.
pub fn least(gas: impl Iterator<Item = Option<u64>>, wei: U256) -> Decimal {
    let mut low: Option<u64> = None;
    for g in gas {
        let Some(g) = g else { return Decimal::ZERO };
        low = Some(low.map_or(g, |l| l.min(g)));
    }
    low.and_then(|g| wei.checked_mul(U256::from(g)))
        .and_then(|w| num::to_decimal(w, num::BNB_DECIMALS))
        .unwrap_or_default()
}

/// Что делает: наименьший газ обмена пула монеты (см. шапку) и виды пулов набора. Принимает: части адаптера, монету.
/// Возвращает: монет газа сети (0 — не вычитать) и виды без повторов. Ошибок нет.
pub fn low(p: &Parts, asset: &Asset) -> (Decimal, Vec<&'static str>) {
    let (Some(coin), Ok(cash)) = (asset.contract, p.tokens.usdt(&p.ctx)) else {
        return (Decimal::ZERO, vec![]);
    };
    let reg = &p.registry;
    let both = |a: Address, b: Address| reg.pair_arcs(a, b).into_iter().chain(reg.pair_arcs(b, a));
    let mids = p.mids.active(&p.ctx);
    let far = mids.iter().flat_map(|m| both(m.address, cash));
    let near = mids.iter().flat_map(|m| both(coin, m.address));
    let pools = both(coin, cash).chain(near).chain(far);
    let kinds = pools
        .map(|e| (e.pool.reference.clone(), kind(&e)))
        .collect::<Vec<_>>();
    (coin_gas(p, asset), kinds_of(&kinds))
}

/// Наименьший газ обмена пула монеты (см. шапку), монет газа сети; 0 — не вычитать. Ошибок нет.
fn coin_gas(p: &Parts, asset: &Asset) -> Decimal {
    let (Some(coin), Some((_, wei))) = (asset.contract, p.gas.known()) else {
        return Decimal::ZERO;
    };
    let ctx = &p.ctx;
    let (Ok(native), Ok(cash)) = (ctx.addr("dex.native_wrapped"), p.tokens.usdt(ctx)) else {
        return Decimal::ZERO;
    };
    if coin == native {
        return Decimal::ZERO;
    }
    let mut other: Vec<Address> = p.mids.active(ctx).iter().map(|m| m.address).collect();
    other.push(cash);
    let pools = other.into_iter().flat_map(|t| {
        let reg = &p.registry;
        reg.pair_arcs(coin, t)
            .into_iter()
            .chain(reg.pair_arcs(t, coin))
    });
    let gas = pools.map(|e| {
        let f = p.checks.pool_arc(&e.pool.reference);
        // Меньшая из двух сторон: сторона обмена зависит от записи пула — низ верен для обеих.
        measured(&e).then(|| f.gas_buy.zip(f.gas_sell).map(|(a, b)| a.min(b)))?
    });
    least(gas, wei)
}

/// Вид пула для счётчиков. Ошибок нет.
pub fn kind(e: &Entry) -> &'static str {
    match e.pool.state {
        PoolState::V2 { .. } => "v2",
        PoolState::V3 { .. } => "v3",
        PoolState::Algebra { .. } => "algebra",
        PoolState::Solidly { .. } => "solidly",
        _ => "other",
    }
}
