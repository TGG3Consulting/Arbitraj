//! Файл: venues/bsc_dex/pools/universe_screen.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.2 проекта «Предотбор по ликвидности до подписки») — найденный пул
//! вселенной подключается к слушателям, только если его ликвидность в USD-монете сети не ниже dex.min_pool_liquidity_usd;
//! ниже — «спит» в SQLite без слушателя (кроме мелких пулов решения 393 — universe_small.rs). Чтение — balanceOf(пул) обоих токенов и decimals() неизвестных токенов пачками Multicall3 окружением
//! служб (очередь служб, вес = число вызовов). Оценка: ликвидность = 2 × (баланс токена с курсом × курс).
//! Курс (Prices, universe_prices.rs): якорь (расчётная монета вселенной) = 1; токен без курса получает курс от подключённого пула с токеном,
//! у которого курс есть (баланс × курс ÷ баланс), — от самого ликвидного такого пула (один шаг пути за раз; путь
//! длиннее — по мере подключения; quote/usd_path.rs этапа 5 заменит). Порядок волн даёт курсы хабов раньше прочих:
//! волна 0 (пары хабов, в т.ч. якорь–обёртка натива) идёт первой. Пул без курса обоих токенов — «не оценён»: повтор в
//! том же куске после курсов куска, затем — в конце прохода волн (universe_live.rs).
//! Этап 2в: виды, чьи токены лежат не на адресе пула (V4 и Infinity CL/Bin — менеджер, Balancer V2/V3 — хранилище),
//! оцениваются по состоянию своим читателем вида (universe_state.rs): те же курсы и порог; пул с нативной валютой
//! (С11) не оценивается (UniStatus.singletons; обычный V4 — с обёрткой, universe_v4n.rs); Bancor V3 — без предотбора. Спящие — в uni_sleep (universe_store.rs):
//! их будит событие добавления ликвидности (universe_wake.rs).
//! Кто вызывает: pools/universe_live.rs, universe_wake.rs.
//! От чего зависит: ctx.rs, num.rs, tokens.rs, pools/{universe_enum (aggregate), universe_state, universe_store}.rs.
//! Настройки: dex.min_pool_liquidity_usd, dex_dex.universe_batch (размер пачки) [bsc_dex].
//!
//! Суд С-8-1 (Н1): в ту же пачку — symbol() безымянных токенов (pools/universe_meta.rs, тикеры вселенной).
//! ERC-20 balanceOf / decimals / symbol — https://eips.ethereum.org/EIPS/eip-20 .

use std::collections::HashSet;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::tokens::Tokens;
use super::universe_enum::{Answer, aggregate};
use super::universe_state::{self, Kind};
use super::registry::Registry;
use super::universe_store::UniPool;

pub use super::universe_prices::Prices;

alloy::sol! {
    interface IUniErc20 {
        function balanceOf(address owner) external view returns (uint256);
    }
}

/// Итог предотбора куска.
#[derive(Default)]
pub struct Verdict {
    /// Подключать: пул и оценка ликвидности (USD-монета сети).
    pub on: Vec<(UniPool, Decimal)>,
    /// Ниже порога — спят.
    pub asleep: usize,
    /// Без курса обоих токенов.
    pub unpriced: Vec<UniPool>,
    /// Ниже порога — сами пулы (для uni_sleep — пробуждение по событию добавления ликвидности).
    pub sleepers: Vec<UniPool>,
    /// Ниже порога, а деньги на одной из сторон есть (наибольшая сторона, USD-монета сети) — решает universe_small.rs.
    pub weak: Vec<(UniPool, Decimal)>,
    /// Не оцениваются (нативная валюта V4 — С11, нет настройки читателя вида).
    pub singletons: usize,
}

/// Оценка прочитанного (чистая функция): `bal` — балансы (token0, token1) каждого пула в целых токенах (None — не
/// прочитан). Курсы учатся по ходу; не оценённые повторяются один раз после курсов куска. Ошибок нет.
pub fn judge(prices: &Prices, pools: Vec<(UniPool, Option<(Decimal, Decimal)>)>, min: Decimal) -> Verdict {
    let mut v = Verdict::default();
    let mut again = Vec::new();
    let mut list = pools;
    for round in 0..2 {
        for (p, bal) in std::mem::take(&mut list) {
            let Some((b0, b1)) = bal else {
                v.asleep += 1;
                v.sleepers.push(p);
                continue;
            };
            let (s0, s1) = (prices.source(&p.token0), prices.source(&p.token1));
            // Решение 669: есть оба курса — считает сторона, чей курс от пула денежнее (хаб, якорь): обмен, принёсший в пул
            // деньги, уменьшает в нём остаток мелкой монеты, и по её стороне пул выглядел беднее.
            let first = s0.map(|x| x.1) >= s1.map(|x| x.1);
            let (a0, a1) = (s0.map(|x| x.0), s1.map(|x| x.0));
            // Переполнение Decimal (огромный баланс × курс) — оценка вне разумного: пул не подключается.
            let usd = match (a0, a1) {
                (Some(x), _) if first => b0.checked_mul(x).and_then(|u| u.checked_mul(Decimal::TWO)),
                (_, Some(y)) => b1.checked_mul(y).and_then(|u| u.checked_mul(Decimal::TWO)),
                _ if round == 0 => {
                    again.push((p, bal));
                    continue;
                }
                _ => {
                    v.unpriced.push(p);
                    continue;
                }
            };
            let Some(usd) = usd.filter(|u| *u >= min && !u.is_zero()) else {
                let side = |a: Option<Decimal>, b: Decimal| a.and_then(|x| b.checked_mul(x)).unwrap_or_default();
                v.weak.push((p, side(a0, b0).max(side(a1, b1))));
                continue;
            };
            // Курс токена без курса — от этого пула (половина ликвидности ÷ его баланс).
            let half = usd / Decimal::TWO;
            // Нулевой баланс — checked_div даёт None, курс не учится.
            if let Some(x) = half.checked_div(b0) {
                prices.learn(p.token0, x, usd);
            }
            if let Some(y) = half.checked_div(b1) {
                prices.learn(p.token1, y, usd);
            }
            v.on.push((p, usd));
        }
        list = std::mem::take(&mut again);
    }
    v
}

/// Предотбор куска пулов (см. шапку). Принимает: окружение служб, Multicall3, размер пачки, токены вселенной (decimals)
/// и её реестр, курсы, пулы. Ошибки: NotConfigured (dex.min_pool_liquidity_usd), узел.
pub async fn screen(
    ctx: &Ctx,
    mc: Address,
    batch: usize,
    (tokens, reg): (&Tokens, &Registry),
    prices: &Prices,
    pools: Vec<UniPool>,
) -> GatewayResult<Verdict> {
    let min = ctx.dec("dex.min_pool_liquidity_usd")?;
    let got = money(ctx, mc, batch, tokens, pools).await?;
    let mut v = judge(prices, got.read, min);
    super::universe_small::admit(ctx, reg, prices, &mut v);
    v.on.extend(got.direct.into_iter().map(|p| (p, Decimal::ZERO)));
    v.singletons = got.skipped;
    Ok(v)
}

/// Деньги куска: балансы (token0, token1) в целых токенах (None — не прочитан), пулы без геттера баланса и число не оцениваемых.
pub(super) struct Money {
    pub read: Vec<(UniPool, Option<(Decimal, Decimal)>)>,
    direct: Vec<UniPool>,
    skipped: usize,
}

/// Чтение денег куска (см. шапку). Ошибки: узел.
pub(super) async fn money(ctx: &Ctx, mc: Address, batch: usize, tokens: &Tokens, pools: Vec<UniPool>) -> GatewayResult<Money> {
    let mut plain = Vec::new();
    let mut state = Vec::new();
    let mut direct = Vec::new();
    let mut skipped = 0;
    // Решение 579, этап 3: нативная валюта V4 — обёртка на месте currency0 до оценки (universe_v4n.rs).
    for p in pools.into_iter().map(|p| super::universe_v4n::native(ctx, p)) {
        match universe_state::kind(ctx, &p) {
            Kind::Erc20 => plain.push(p),
            Kind::Direct => direct.push(p),
            Kind::Skip => skipped += 1,
            k => state.push((p, k)),
        }
    }
    let unknown: Vec<Address> = plain
        .iter()
        .chain(state.iter().map(|x| &x.0))
        .flat_map(|p| [p.token0, p.token1])
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|t| tokens.decimals_known(*t).is_none())
        .collect();
    // Суд С-8-1 (Н1): тикеры безымянных токенов — symbol() той же пачкой, что decimals (universe_meta.rs).
    let nameless: Vec<Address> = plain.iter().chain(state.iter().map(|x| &x.0)).flat_map(|p| [p.token0, p.token1])
        .collect::<HashSet<_>>().into_iter().filter(|t| super::universe_meta::unnamed(tokens, *t)).collect();
    let mut calls: Vec<(Address, Bytes)> = super::universe_meta::calls(&unknown, &nameless);
    for p in &plain {
        let bal = |t: Address| (t, Bytes::from(IUniErc20::balanceOfCall { owner: p.address }.abi_encode()));
        calls.push(bal(p.token0));
        calls.push(bal(p.token1));
    }
    let mut got: Vec<Answer> = Vec::with_capacity(calls.len());
    for part in calls.chunks(batch.max(1)) {
        got.extend(aggregate(ctx, mc, part).await?);
    }
    let used = super::universe_meta::take(ctx, tokens, (&unknown, &nameless), &got);
    let whole = |t: Address, v: U256| num::to_decimal(v, tokens.decimals_known(t)?);
    let amount = |t: Address, a: &Answer| -> Option<Decimal> {
        whole(t, IUniErc20::balanceOfCall::abi_decode_returns(a.as_ref().ok()?).ok()?)
    };
    let rest = &got[used..];
    let mut read: Vec<(UniPool, Option<(Decimal, Decimal)>)> = plain
        .into_iter()
        .zip(rest.chunks(2))
        .map(|(p, a)| {
            let b = amount(p.token0, &a[0]).zip(a.get(1).and_then(|x| amount(p.token1, x)));
            (p, b)
        })
        .collect();
    let raw = universe_state::read(ctx, mc, batch, &state).await?;
    for ((p, _), r) in state.into_iter().zip(raw) {
        let b = r.and_then(|(x, y)| whole(p.token0, x).zip(whole(p.token1, y)));
        read.push((p, b));
    }
    Ok(Money { read, direct, skipped })
}
