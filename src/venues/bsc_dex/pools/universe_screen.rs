//! Файл: venues/bsc_dex/pools/universe_screen.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.2 проекта «Предотбор по ликвидности до подписки») — найденный пул
//! вселенной подключается к слушателям, только если его ликвидность в USD-монете сети не ниже dex.min_pool_liquidity_usd;
//! ниже — «спит» в SQLite без слушателя (кроме мелких пулов решения 393 — universe_small.rs). Чтение — balanceOf(пул) обоих токенов пачками Multicall3 окружением
//! служб (очередь служб, вес = число вызовов). Оценка — universe_judge.rs.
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
//! Суд С-8-1 (Н1): тикеры — symbol() безымянных монет (pools/universe_meta.rs). Решение 669: имена и decimals спрашиваются только у
//! монет прошедших пулов — у спящих монет сотни тысяч, а нужны они, когда пул проснулся.
//! ERC-20 balanceOf / decimals / symbol — https://eips.ethereum.org/EIPS/eip-20 .

use std::collections::{HashMap, HashSet};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::tokens::Tokens;
use super::registry::Registry;
use super::universe_enum::{Answer, chunked};
use super::universe_state::{self, Kind};
use super::universe_store::UniPool;

pub use super::universe_judge::{Bal, Verdict, judge};
pub use super::universe_prices::Prices;

alloy::sol! {
    interface IUniErc20 {
        function balanceOf(address owner) external view returns (uint256);
    }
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
    let got = money(ctx, mc, batch, (tokens, prices), pools).await?;
    let raw: HashMap<String, Option<Raw>> = got.read.iter().map(|(p, r)| (p.key(), *r)).collect();
    let bal = |p: &UniPool| whole(tokens, p, raw.get(&p.key()).copied().flatten());
    let (mut v, mut list) = (Verdict::default(), got.read.into_iter().map(|x| x.0).collect::<Vec<_>>());
    loop {
        let read = list.into_iter().map(|p| (bal(&p), p)).map(|(b, p)| (p, b)).collect();
        let mut w = judge(prices, read, min);
        // Монеты прошедших: decimals и имена. Второй счёт по ним же учит курсы монет, чьи decimals до этого не знали.
        if meet(ctx, mc, batch, tokens, &w.on).await? {
            judge(prices, w.on.iter().map(|(p, _)| (p.clone(), bal(p))).collect(), min);
        }
        let more = !w.on.is_empty() && !w.unpriced.is_empty();
        v.on.append(&mut w.on);
        v.weak.append(&mut w.weak);
        w.sleepers.into_iter().for_each(|p| v.sleep(p));
        list = w.unpriced;
        if !more {
            break;
        }
    }
    v.unpriced = list;
    super::universe_small::admit(ctx, reg, prices, &mut v);
    meet(ctx, mc, batch, tokens, &v.on).await?;
    // Монета без decimals() — не ERC-20: пул спит.
    let known = |p: &UniPool| tokens.decimals_known(p.token0).is_some() && tokens.decimals_known(p.token1).is_some();
    let (on, other): (Vec<_>, Vec<_>) = std::mem::take(&mut v.on).into_iter().partition(|x| known(&x.0));
    v.on = on;
    other.into_iter().for_each(|x| v.sleep(x.0));
    v.on.extend(got.direct.into_iter().map(|p| (p, Decimal::ZERO)));
    v.singletons = got.skipped;
    Ok(v)
}

/// Остатки (token0, token1) в минимальных единицах.
pub(super) type Raw = (U256, U256);

/// Остатки в целых токенах. None — не прочитан или число не помещается. Ошибок нет.
fn whole(tokens: &Tokens, p: &UniPool, raw: Option<Raw>) -> Option<Bal> {
    let one = |t: Address, v: U256| tokens.decimals_known(t).map(|d| num::to_decimal(v, d));
    let (a, b) = raw.map(|(a, b)| (one(p.token0, a), one(p.token1, b)))?;
    (a != Some(None) && b != Some(None)).then_some((a.flatten(), b.flatten()))
}

/// Decimals и имена монет пулов `on`, если их ещё не знаем. Возвращает: спрашивали ли decimals. Ошибки: узел.
async fn meet(ctx: &Ctx, mc: Address, batch: usize, tokens: &Tokens, on: &[(UniPool, Decimal)]) -> GatewayResult<bool> {
    let coins: HashSet<Address> = on.iter().flat_map(|(p, _)| [p.token0, p.token1]).collect();
    let unknown: Vec<Address> = coins.iter().copied().filter(|t| tokens.decimals_known(*t).is_none()).collect();
    let nameless: Vec<Address> = coins.into_iter().filter(|t| super::universe_meta::unnamed(tokens, *t)).collect();
    let got = chunked(ctx, mc, batch, &super::universe_meta::calls(&unknown, &nameless)).await?;
    super::universe_meta::take(ctx, tokens, (&unknown, &nameless), &got);
    Ok(!unknown.is_empty())
}

/// Деньги куска: остатки пулов (None — не прочитан), пулы без геттера баланса и число не оцениваемых.
pub(super) struct Money {
    pub read: Vec<(UniPool, Option<Raw>)>,
    direct: Vec<UniPool>,
    skipped: usize,
}

/// Чтение денег куска (см. шапку). Decimals спрашиваются только у монет с курсом (якорь): без курса они не нужны, а у спящих
/// таких монет сотни тысяч — ни запросов, ни памяти на них. Ошибки: узел.
pub(super) async fn money(
    ctx: &Ctx,
    mc: Address,
    batch: usize,
    (tokens, prices): (&Tokens, &Prices),
    pools: Vec<UniPool>,
) -> GatewayResult<Money> {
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
        .filter(|t| tokens.decimals_known(*t).is_none() && prices.get(t).is_some())
        .collect();
    let mut calls: Vec<(Address, Bytes)> = super::universe_meta::calls(&unknown, &[]);
    for p in &plain {
        let bal = |t: Address| (t, Bytes::from(IUniErc20::balanceOfCall { owner: p.address }.abi_encode()));
        calls.extend([bal(p.token0), bal(p.token1)]);
    }
    let got = chunked(ctx, mc, batch, &calls).await?;
    let used = super::universe_meta::take(ctx, tokens, (&unknown, &[]), &got);
    let amount = |a: &Answer| IUniErc20::balanceOfCall::abi_decode_returns(a.as_ref().ok()?).ok();
    let rest = got[used..].chunks(2);
    let mut read: Vec<(UniPool, Option<Raw>)> =
        plain.into_iter().zip(rest).map(|(p, a)| (p, amount(&a[0]).zip(a.get(1).and_then(amount)))).collect();
    let raw = universe_state::read(ctx, mc, batch, &state).await?;
    read.extend(state.into_iter().map(|x| x.0).zip(raw));
    Ok(Money { read, direct, skipped })
}
