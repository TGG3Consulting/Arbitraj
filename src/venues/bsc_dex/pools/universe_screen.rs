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
//! Синглтоны (V4, Infinity: баланс менеджера — общий на все пулы) предотбором по балансу не оцениваются — считаются
//! (UniStatus.singletons), остаются в SQLite; их подключение по чтению состояния своим читателем вида — не сделано
//! (docs/TASKS.md).
//! Кто вызывает: pools/universe_live.rs.
//! От чего зависит: ctx.rs, num.rs, tokens.rs, pools/universe_enum.rs (aggregate), pools/universe_store.rs (UniPool).
//! Настройки: dex.min_pool_liquidity_usd, dex_dex.universe_batch (размер пачки) [bsc_dex].
//!
//! ERC-20 balanceOf / decimals — https://eips.ethereum.org/EIPS/eip-20 .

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
use super::universe_store::UniPool;

alloy::sol! {
    interface IUniErc20 {
        function balanceOf(address owner) external view returns (uint256);
        function decimals() external view returns (uint8);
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
    /// Синглтоны — без предотбора по балансу.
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
            let Some(usd) = usd else {
                v.asleep += 1;
                continue;
            };
            if usd < min || usd.is_zero() {
                v.asleep += 1;
                continue;
            }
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
    let (single, plain): (Vec<UniPool>, Vec<UniPool>) = pools.into_iter().partition(|p| p.id.is_some());
    let unknown: Vec<Address> = plain
        .iter()
        .flat_map(|p| [p.token0, p.token1])
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|t| tokens.decimals_known(*t).is_none())
        .collect();
    let dec_call = Bytes::from(IUniErc20::decimalsCall {}.abi_encode());
    let mut calls: Vec<(Address, Bytes)> = unknown.iter().map(|t| (*t, dec_call.clone())).collect();
    for p in &plain {
        let bal = |t: Address| (t, Bytes::from(IUniErc20::balanceOfCall { owner: p.address }.abi_encode()));
        calls.push(bal(p.token0));
        calls.push(bal(p.token1));
    }
    let mut got: Vec<Answer> = Vec::with_capacity(calls.len());
    for part in calls.chunks(batch.max(1)) {
        got.extend(aggregate(ctx, mc, part).await?);
    }
    for (t, a) in unknown.iter().zip(&got) {
        if let Some(d) = a.as_ref().ok().and_then(|b| IUniErc20::decimalsCall::abi_decode_returns(b).ok()) {
            tokens.remember_decimals(*t, d);
        }
    }
    let amount = |t: Address, a: &Answer| -> Option<Decimal> {
        let v: U256 = IUniErc20::balanceOfCall::abi_decode_returns(a.as_ref().ok()?).ok()?;
        num::to_decimal(v, tokens.decimals_known(t)?)
    };
    let rest = &got[unknown.len()..];
    let read: Vec<(UniPool, Option<(Decimal, Decimal)>)> = plain
        .into_iter()
        .zip(rest.chunks(2))
        .map(|(p, a)| {
            let b = amount(p.token0, &a[0]).zip(a.get(1).and_then(|x| amount(p.token1, x)));
            (p, b)
        })
        .collect();
    let mut v = judge(prices, read, min);
    v.singletons = single.len();
    Ok(v)
}
