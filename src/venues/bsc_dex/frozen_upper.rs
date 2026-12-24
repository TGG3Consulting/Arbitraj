//! Файл: venues/bsc_dex/frozen_upper.rs
//! Что делает: решение 602 (t159 рев.1) — прямые доказанного верха прибыли стороны DEX по снимку пулов (контракт
//! gateway/frozen.rs FrozenQuote::upper): первая — верх курса ρ с наименьшим газом обмена (quote/bound_graph.rs,
//! bound_gas.rs), остальные — касательные (quote/bound_dual.rs). Те же пулы, налоги и комиссии, что у котировки по этому
//! снимку. Метод не действует (класс): вид пула не из белого списка (pool_kind), маршруты ≥ 3 хопов при пуле между
//! промежуточными (mid_pool), налоги монеты не измерены (taxes), decimals (decimals), пути нет (no_route), нет
//! необязательного места процессора (cpu), число не помещается (overflow), нет данных (no_data).
//! Счёт — в потоке счёта и только на свободном фоновом месте (gateway/cpu_budget.rs optional_quote ставит вызывающий).
//! Кто вызывает: venues/bsc_dex/frozen.rs (FrozenDex), тесты (line).
//! От чего зависит: quote/{bound_dual, bound_empty, bound_gas, bound_graph, bound_set, bound_rate, cpu}.rs, check/state.rs, tokens.rs.
//! Настройки: dex.router_mode, dex.route_max_hops, dex.native_wrapped, dex.v2_fee_pct [площадка DEX].

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{Asset, CheckState, Side};
use crate::gateway::rate_bound::{UpperAsk, UpperLine, UpperReply};

use super::pools::registry::Entry;
use super::quote::bound_dual::{MidIn, Net, PoolIn};
use super::quote::bound_empty::{giving, pair};
use super::quote::bound_gas::{kind, least, measured, white};
use super::quote::bound_graph::rho_raw;
use super::quote::bound_rate::{mul_up, pow10};
use super::quote::{Quoting, bound_set, cpu};

type Na = (&'static str, String);

/// Что делает: прямая (см. шапку) в потоке счёта. Принимает: окружение котировки снимка, монету, сторону, запрос.
/// Возвращает и ошибки: UpperReply.
pub(super) async fn upper(q: &Quoting, asset: &Asset, side: Side, ask: &UpperAsk) -> UpperReply {
    let (own, asset, ask) = (q.clone(), asset.clone(), ask.clone());
    let work = async move { Ok(line(&own, &asset, side, &ask)) };
    match cpu::run(&q.ctx, Box::pin(work)).await {
        Ok(r) => r,
        Err(e) => Err(("cpu", e.message)),
    }
}

/// Что делает: то же без потока счёта (тесты на записях — напрямую). Принимает и возвращает: как upper.
pub fn line(q: &Quoting, asset: &Asset, side: Side, ask: &UpperAsk) -> UpperReply {
    let ctx = &q.ctx;
    let no = |w: &str| ("no_data", w.to_string());
    let coin = asset
        .contract
        .ok_or_else(|| no("нет адреса контракта монеты"))?;
    let cash = q.tokens.usdt(ctx).map_err(|e| ("no_data", e.message))?;
    match q.checks.coin(&coin).map(|c| c.taxes) {
        Some(CheckState::Known(t))
            if [t.buy_pct, t.sell_pct, t.transfer_pct]
                .iter()
                .all(|x| !x.is_sign_negative()) => {}
        _ => {
            return Err((
                "taxes",
                "налоги монеты не измерены или отрицательные".into(),
            ));
        }
    }
    let dec = |t: Address| {
        q.tokens
            .decimals_known(t)
            .ok_or(("decimals", format!("decimals {t} не известны")))
    };
    let (dc, du) = (dec(coin)?, dec(cash)?);
    let hops = bound_set::hop_limit(ctx).map_err(|w| ("no_data", w))?;
    let mids: Vec<Address> = q
        .mids
        .active(ctx)
        .iter()
        .map(|m| m.address)
        .filter(|m| *m != coin && *m != cash)
        .collect();
    let sell = side == Side::Sell;
    // Решение 632: пул, который в эту сторону доказанно ничего не отдаёт, в верх не идёт.
    let way = if sell { (coin, cash) } else { (cash, coin) };
    let direct = giving(q, coin, cash, way);
    let around: Vec<(Address, Vec<Entry>, Vec<Entry>)> = mids
        .iter()
        .map(|m| (*m, giving(q, coin, *m, way), giving(q, *m, cash, way)))
        .collect();
    // Маршрут длиннее двух обменов через пул двух промежуточных — двойственная оценка его не покрывает.
    let between = |i: usize, a: Address| mids[i + 1..].iter().any(|b| !pair(q, a, *b).is_empty());
    if hops >= 3 && mids.iter().enumerate().any(|(i, a)| between(i, *a)) {
        return Err((
            "mid_pool",
            "пул между промежуточными при маршруте ≥ 3 хопов".into(),
        ));
    }
    let all: Vec<Entry> = direct
        .iter()
        .chain(around.iter().flat_map(|x| x.1.iter().chain(&x.2)))
        .cloned()
        .collect();
    if let Some(e) = all.iter().find(|e| !white(e)) {
        return Err((
            "pool_kind",
            format!("{}: вид пула не из белого списка", e.family.title),
        ));
    }
    let pools: Vec<_> = all
        .iter()
        .map(|e| (e.pool.reference.clone(), kind(e)))
        .collect();
    let rho = |pools: &[Entry],
               from: (Address, u8),
               to: (Address, u8),
               via: &[Address]|
     -> Result<Decimal, Na> {
        let raw = rho_raw(ctx, pools, from.0, to.0, via, hops)?;
        let m = pow10(i32::from(from.1) - i32::from(to.1));
        m.and_then(|m| mul_up(raw, m))
            .ok_or_else(|| ("overflow", "курс не помещается в число".into()))
    };
    let (c, u) = ((coin, dc), (cash, du));
    let best = if sell {
        rho(&all, c, u, &mids)?
    } else {
        rho(&all, u, c, &mids)?
    };
    // Газ пула — меньшая из сторон замера; нет замера, форк V2 или монета газовая — 0 (bound_gas.rs).
    let native = ctx.addr("dex.native_wrapped").ok();
    let wei = q
        .gas
        .known()
        .map(|g| g.1)
        .filter(|_| native.is_some_and(|n| n != coin));
    let gas_of = |e: &Entry| -> Option<u64> {
        let f = q.checks.pool_arc(&e.pool.reference);
        measured(e).then(|| f.gas_buy.zip(f.gas_sell).map(|(a, b)| a.min(b)))?
    };
    let gas = |e: &Entry| {
        wei.map_or(Decimal::ZERO, |w| least(std::iter::once(gas_of(e)), w)) * ask.gas_price
    };
    let own = || direct.iter().chain(around.iter().flat_map(|x| &x.1));
    let Some(x) = ask.at else {
        let low = own().map(gas).min().unwrap_or_default();
        return Ok(UpperLine {
            slope: best,
            add: -low,
            pools,
            partial: false,
        });
    };
    let one = Decimal::ONE;
    let part = |v: &[Entry]| {
        v.iter()
            .map(|e| PoolIn {
                entry: e.clone(),
                gas: gas(e),
            })
            .collect::<Vec<_>>()
    };
    let mut net = Net {
        sell,
        coin: c,
        cash: u,
        direct: part(&direct),
        mids: vec![],
        price: if sell {
            best
        } else {
            one.checked_div(best).ok_or_else(|| no("курс монеты 0"))?
        },
    };
    for (m, a, b) in around.iter().filter(|x| !x.1.is_empty() && !x.2.is_empty()) {
        let t = (*m, dec(*m)?);
        let r = if sell {
            rho(b, t, u, &[])?
        } else {
            rho(b, u, t, &[])?
        };
        let price = if sell {
            r
        } else {
            one.checked_div(r)
                .ok_or_else(|| no("курс промежуточной 0"))?
        };
        net.mids.push(MidIn {
            token: t,
            coin: part(a),
            cash: part(b),
            price,
        });
    }
    let t = net
        .line(ctx, x, ask.k, ask.want, ask.tol)
        .map_err(|w| ("overflow", w.to_string()))?;
    Ok(UpperLine {
        slope: t.slope,
        add: t.add,
        pools,
        partial: false,
    })
}
