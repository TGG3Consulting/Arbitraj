//! Файл: venues/bsc_dex/pools/universe_screen.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.2 проекта «Предотбор по ликвидности до подписки») — найденный пул
//! вселенной подключается к слушателям, только если его ликвидность в USD-монете сети не ниже dex.min_pool_liquidity_usd;
//! ниже — «спит» в SQLite без слушателя (пробуждение — новым проходом волн и событием создания; Mint — не сделан,
//! docs/TASKS.md). Чтение — balanceOf(пул) обоих токенов и decimals() неизвестных токенов пачками Multicall3 окружением
//! служб (очередь служб, вес = число вызовов). Оценка: ликвидность = 2 × (баланс токена с курсом × курс).
//! Курс (Prices): якорь (расчётная монета вселенной) = 1; токен без курса получает курс от подключённого пула с токеном,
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

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::tokens::Tokens;
use super::universe_enum::{Answer, aggregate};
use super::universe_state::{self, Kind};
use super::universe_store::UniPool;

alloy::sol! {
    interface IUniErc20 {
        function balanceOf(address owner) external view returns (uint256);
    }
}

/// Курсы токенов вселенной: токен → (USD-монеты сети за целый токен, ликвидность пула-источника). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Prices(Arc<RwLock<HashMap<Address, (Decimal, Decimal)>>>);

impl Prices {
    /// Курс токена. Ошибок нет.
    pub fn get(&self, t: &Address) -> Option<Decimal> {
        self.0.read().unwrap_or_else(|p| p.into_inner()).get(t).map(|x| x.0)
    }

    /// Якорь — курс 1 навсегда. Ошибок нет.
    pub fn anchor(&self, t: Address) {
        self.0.write().unwrap_or_else(|p| p.into_inner()).insert(t, (Decimal::ONE, Decimal::MAX));
    }

    /// Курс от пула ликвидности `liq`: берётся, если курса нет или прежний источник мельче. Ошибок нет.
    fn learn(&self, t: Address, price: Decimal, liq: Decimal) {
        let mut g = self.0.write().unwrap_or_else(|p| p.into_inner());
        if g.get(&t).is_none_or(|x| x.1 < liq) {
            g.insert(t, (price, liq));
        }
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
            // Переполнение Decimal (огромный баланс × курс) — оценка вне разумного: пул не подключается.
            let usd = match (prices.get(&p.token0), prices.get(&p.token1)) {
                (Some(x), _) => b0.checked_mul(x).and_then(|u| u.checked_mul(Decimal::TWO)),
                (None, Some(y)) => b1.checked_mul(y).and_then(|u| u.checked_mul(Decimal::TWO)),
                (None, None) if round == 0 => {
                    again.push((p, bal));
                    continue;
                }
                (None, None) => {
                    v.unpriced.push(p);
                    continue;
                }
            };
            let Some(usd) = usd.filter(|u| *u >= min && !u.is_zero()) else {
                v.asleep += 1;
                v.sleepers.push(p);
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

/// Предотбор куска пулов (см. шапку). Принимает: окружение служб, Multicall3, размер пачки, токены вселенной (decimals),
/// курсы, пулы. Ошибки: NotConfigured (dex.min_pool_liquidity_usd), узел.
pub async fn screen(
    ctx: &Ctx,
    mc: Address,
    batch: usize,
    tokens: &Tokens,
    prices: &Prices,
    pools: Vec<UniPool>,
) -> GatewayResult<Verdict> {
    let min = ctx.dec("dex.min_pool_liquidity_usd")?;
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
    let mut v = judge(prices, read, min);
    v.on.extend(direct.into_iter().map(|p| (p, Decimal::ZERO)));
    v.singletons = skipped;
    Ok(v)
}
