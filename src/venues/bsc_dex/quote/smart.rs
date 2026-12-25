//! Файл: venues/bsc_dex/quote/smart.rs
//! Что делает: поиск «умного» маршрута (решение 38) — деление объёма между пулами монеты с расчётной монетой площадки
//! у DEX умного роутера (dex.universal_router = smart.universal_router, pools/dex_rules.rs smart_ok; на BSC — PancakeSwap
//! V2, V3, Infinity CL, Infinity Bin) и путями через промежуточные монеты: объём режется на шаги по smart.split_step_pct, каждый шаг отдаётся пулу,
//! где он выгоднее всего с учётом уже отданных ему шагов (покупка — меньше расчётной монеты за шаг, продажа — больше),
//! не больше smart.max_splits пулов. Расчёт доли в пуле — тот же, что у прямого режима (quote/direct.rs::calc).
//! Монета с налогом (покупки, продажи или перевода) — только пулы V2: в V3 и Infinity вход с налогом откатывается,
//! а минимум выхода проверяется не по факту (research/flow/bsc_smart_router.md, раздел 4.1).
//! Кто вызывает: quote/smart_quote.rs.
//! От чего зависит: quote/split_grid.rs (решение 666), quote/direct.rs, quote/via.rs, quote/path.rs, quote/select.rs, pools/registry.rs, pools/families.rs.
//! Настройки: smart.max_splits, smart.split_step_pct [bsc_dex]; через вызываемые — см. их шапки.
//!
//! Только пулы DEX умного роутера: Universal Router вычисляет адреса пар V2 и пулов V3 только по фабрикам своего DEX
//! (на BSC — PancakeSwap) — research/flow/bsc_smart_router.md, раздел 1.4 (V2SwapRouter.sol#L60-L62, V3SwapRouter.sol#L152-L156).
//! Доля через промежуточную монету (решение 52): по каждой промежуточной — одна лучшая пара пулов DEX умного роутера
//! («промежуточная — расчётная» и «монета — промежуточная», quote/via.rs) как отдельный кандидат деления (у двух долей
//! через одну промежуточную общий пул P1 — их ликвидность не независима, поэтому пара одна).
//! Шаги долей — как у официального маршрутизатора (доли входа с шагом в процентах) — там же, раздел 3.1.

use rust_decimal::Decimal;

use crate::core::types::Side;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::pools::mids::Mid;
use super::super::pools::registry::Entry;
use super::graph_split::grid;
use super::path::Path;
use super::smart_ways::{Slot, calc, pairs, pools};
use super::via::Via;

/// Умный маршрут: доли объёма по пулам PancakeSwap и путям через промежуточные. Принимает: расчёт путей, тикер,
/// количество, пулы монеты с USDT, промежуточные с decimals. Возвращает: доли (пути).
/// Ошибки: NotConfigured (smart.*), NoRoute (нет пригодного кандидата — с причинами).
pub fn best(
    v: &Via<'_>,
    ticker: &str,
    qty: Decimal,
    entries: &[Entry],
    mids: &[(Mid, u8)],
) -> GatewayResult<Vec<Path>> {
    let ctx = &v.q.ctx;
    let max_splits = usize::try_from(ctx.int("smart.max_splits")?).unwrap_or(usize::MAX);
    let step_pct = ctx.dec("smart.split_step_pct")?;
    if step_pct <= Decimal::ZERO || step_pct > Decimal::ONE_HUNDRED || max_splits == 0 {
        return Err(ctx.not_set(
            "smart.split_step_pct",
            "smart.split_step_pct должен быть в (0; 100], smart.max_splits — больше нуля",
        ));
    }
    let (mut ways, mut why) = pools(v.q, entries, v.side, v.usdt_dec);
    ways.extend(pairs(v, mids, qty, &mut why));
    let mut slots: Vec<Slot> = ways
        .into_iter()
        .map(|way| Slot {
            way,
            qty: Decimal::ZERO,
            got: None,
        })
        .collect();
    let unit = qty * step_pct / Decimal::ONE_HUNDRED;
    // Решение 666: сумма долей равна запросу точно (split_grid.rs).
    let mut grid = grid::Grid::new(qty, unit, step_pct);
    let mut left = qty;
    while left > Decimal::ZERO {
        let step = grid.next(left);
        let used = slots.iter().filter(|s| s.got.is_some()).count();
        let mut pick: Option<(usize, Path, Decimal)> = None;
        for (i, s) in slots.iter().enumerate() {
            if s.got.is_none() && used >= max_splits {
                continue;
            }
            let Ok(p) = calc(v, &s.way, s.qty + step) else {
                continue;
            };
            let before = s.got.as_ref().map_or(Decimal::ZERO, |c| c.usdt);
            let delta = p.usdt - before;
            let better = pick.as_ref().is_none_or(|(_, _, d)| match v.side {
                Side::Buy => delta < *d,
                Side::Sell => delta > *d,
            });
            if better {
                pick = Some((i, p, delta));
            }
        }
        // Ни один кандидат не принимает шаг целиком — дальше объём не делится (исполнимое меньше запрошенного).
        let Some((i, mut p, _)) = pick else { break };
        let mut all = slots[i].qty + step;
        // Последний шаг продажи: дробь меньше единицы токена должна помещаться и с округлением вверх (как у графа).
        if v.side == Side::Sell
            && step == left
            && grid::up(all, v.coin_dec).is_some_and(|x| calc(v, &slots[i].way, x).is_err())
            && let Some(cut) = grid::down(all, v.coin_dec)
            && let Ok(x) = calc(v, &slots[i].way, cut)
        {
            (all, p) = (cut, x);
        }
        slots[i].qty = all;
        slots[i].got = Some(p);
        left -= step;
    }
    let legs: Vec<Path> = slots.into_iter().filter_map(|s| s.got).collect();
    if legs.is_empty() {
        return Err(ctx.err(
            ErrorCode::NoRoute,
            format!(
                "{ticker}: умный маршрут — нет пригодного пула DEX умного роутера (smart.universal_router) ({})",
                why.join("; ")
            ),
        ));
    }
    Ok(legs)
}
