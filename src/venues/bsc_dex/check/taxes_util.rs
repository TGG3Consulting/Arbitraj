//! Файл: venues/bsc_dex/check/taxes_util.rs
//! Что делает: части проверки налогов: пулы монеты для пробы (глубокие в оба направления или мелкие, где пробный
//! круг проходит, — решение 393; порядок V2 → V3 → V4), налог в
//! процентах по паре «отправлено / дошло» и выбор источника встречного токена для пробы. Налоги пула по замеру пробы и
//! налоги монеты по пулам — check/pool_taxes.rs (решение 146).
//! Решение 583 (D): probe_pools_with — пул с одной глубокой стороной, ребро графа, — в пробу кругом вне предела пары.
//! Решение 583 (G): пулы выключенной DEX (dex.pool_enabled = нет) не пробуются (pools/dex_off.rs).
//! Пулы монеты для пробы (probe_pools, probe_pools_with) — check/probe_pools.rs (решение 583, В3 критики: вынос).
//! Кто вызывает: check/taxes.rs, check/pool_taxes.rs, check/service_tax_calls.rs, check/source_uni.rs.
//! От чего зависит: pools/registry.rs, node/call.rs, num.rs, quote/select.rs, quote/side_fit.rs.
//! Настройки: через quote/select.rs — dex.min_pool_liquidity_usd; через quote/side_fit.rs — check.probe_usdt,
//! dex.quoter_max_diff_pct.
//!
//! Налог, % = (ожидалось − пришло) / ожидалось · 100 — research/flow/bsc_dex.md, раздел 6.
//! balanceOf — EIP-20: https://eips.ethereum.org/EIPS/eip-20#balanceof

use std::collections::HashMap;
use std::sync::Mutex;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::call;
use super::super::num;
use super::super::pools::registry::{Entry, Registry};

/// Налог, %: (отправлено − дошло) / отправлено · 100 (дошло больше — 0). Принимает: суммы в минимальных единицах,
/// знаки токена. Возвращает: None — отправлено 0 или не переводится. Ошибок нет.
pub fn pct(sent: U256, got: U256, decimals: u8) -> Option<Decimal> {
    let s = num::to_decimal(sent, decimals)?;
    let g = num::to_decimal(got.min(sent), decimals)?;
    if s.is_zero() {
        None
    } else {
        Some((s - g) / s * Decimal::ONE_HUNDRED)
    }
}

/// Балансы встречного токена у пулов реестра — на один проход проверки налогов: пачка balanceOf по всем пулам
/// читается один раз на токен за проход, а не на каждую монету и пул (так проход стоит в разы меньше CU узла).
/// Баланс мог измениться за проход — тогда перевод из источника в пробе откатится, и это «не выполнена», не вердикт.
#[derive(Default)]
pub struct Sources {
    /// Токен → пулы по убыванию баланса.
    pub(super) by_token: Mutex<HashMap<Address, Vec<(Address, U256)>>>,
    /// Решение 750: то же для пулов, где токен — монета записи.
    by_coin: Mutex<HashMap<Address, Vec<(Address, U256)>>>,
}

/// Источник встречного токена (USDT или промежуточной монеты) для пробы: пул V2/V3 реестра (не проверяемый)
/// с наибольшим балансом этого токена ≥ суммы пробы. Кандидаты — только достоверные пулы с этим встречным токеном,
/// прошедшие фильтр ликвидности (`deep`): у мелких и чужих пулов баланс не нужен, пачка balanceOf в разы меньше.
/// Решение 750: таких нет, нет и общего контракта — пулы, где токен лежит монетой записи (порядок списка промежуточных меняет её
/// сторону, а деньги в пуле те же): раньше источника не было, и пул не торговался без срока. Прежние запросы те же.
/// Ошибки: узел. None — такого пула нет.
pub async fn quote_source(
    ctx: &Ctx,
    reg: &Registry,
    sources: &Sources,
    usdt: Address,
    exclude: Option<Address>,
    need: U256,
    deep: impl Fn(&Entry) -> bool,
) -> GatewayResult<Option<Address>> {
    let known = sources
        .by_token
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&usdt)
        .cloned();
    let list = match known {
        Some(l) => l,
        None => {
            let pools: Vec<Address> = reg
                .refs()
                .into_iter()
                // Решение 295: пары многомонетного пула (PoolRef::Multi) источником USDT не берутся — как пары
                // общего контракта (Member): только пул со своим контрактом и ссылкой Contract.
                .filter_map(|r| match (&r, reg.entry(&r)) {
                    (PoolRef::Contract(a), Some(e)) if e.valid && e.usdt == usdt && deep(&e) => {
                        Some(*a)
                    }
                    _ => None,
                })
                .collect();
            let calls: Vec<_> = pools
                .iter()
                .map(|a| IERC20::balanceOfCall { owner: *a })
                .collect();
            let balances = call::view_many(ctx, usdt, &calls, "latest").await?;
            let mut l: Vec<(Address, U256)> = pools.into_iter().zip(balances).collect();
            l.sort_by_key(|x| std::cmp::Reverse(x.1));
            sources
                .by_token
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(usdt, l.clone());
            l
        }
    };
    let own = list
        .into_iter()
        .find(|(a, b)| Some(*a) != exclude && *b >= need)
        .map(|(a, _)| a);
    if own.is_some() {
        return Ok(own);
    }
    match common(ctx, reg, usdt, need).await? {
        Some(a) => Ok(Some(a)),
        None => other_side(ctx, reg, sources, usdt, exclude, need, deep).await,
    }
}

/// Решение 750: пул годен источником `token`: токен в нём встречный (как раньше) или он монета записи и налога в пуле не измерено —
/// перевод из пары с налогом дошёл бы не весь, проба откатилась бы и дала ложный голос «не прошла». Ошибок нет.
pub fn whole_source(checks: &super::state::Checks, token: Address, e: &Entry) -> bool {
    let taxed = |t: &super::state::PoolTaxes| t.buy_pct > Decimal::ZERO || t.sell_pct.is_some_and(|x| x > Decimal::ZERO);
    e.usdt == token || !checks.pool_arc(&e.pool.reference).taxes.as_ref().is_some_and(taxed)
}

/// Решение 750: источник среди пулов, где токен — монета записи (см. quote_source). Балансы читаются раз на токен за проход.
/// Принимает, возвращает, ошибки: как quote_source.
async fn other_side(
    ctx: &Ctx,
    reg: &Registry,
    sources: &Sources,
    token: Address,
    exclude: Option<Address>,
    need: U256,
    deep: impl Fn(&Entry) -> bool,
) -> GatewayResult<Option<Address>> {
    let known = sources.by_coin.lock().unwrap_or_else(|p| p.into_inner()).get(&token).cloned();
    let list = match known {
        Some(l) => l,
        None => {
            let own = |e: &Entry| match &e.pool.reference {
                PoolRef::Contract(a) if e.valid && deep(e) => Some(*a),
                _ => None,
            };
            let pools: Vec<Address> = reg.by_coin(&token).iter().filter_map(own).collect();
            let calls: Vec<_> = pools.iter().map(|a| IERC20::balanceOfCall { owner: *a }).collect();
            let balances = call::view_many(ctx, token, &calls, "latest").await?;
            let l: Vec<(Address, U256)> = pools.into_iter().zip(balances).collect();
            sources.by_coin.lock().unwrap_or_else(|p| p.into_inner()).insert(token, l.clone());
            l
        }
    };
    let best = list.into_iter().filter(|(a, b)| Some(*a) != exclude && *b >= need).max_by_key(|x| x.1);
    Ok(best.map(|(a, _)| a))
}

/// Решение 687, дополнение: своего пула с токеном нет (у USDe на Ethereum все глубокие пулы — в Uniswap V4) — источник общий
/// контракт пулов-синглтонов (менеджер V4, хранилище Infinity, ядро Ekubo): на нём лежат токены всех его пулов. Спрашивается,
/// только если у пулов со своим контрактом суммы не нашлось. Возвращает: контракт с наибольшим остатком ≥ `need`; None — нет.
/// Ошибки: узел.
async fn common(ctx: &Ctx, reg: &Registry, token: Address, need: U256) -> GatewayResult<Option<Address>> {
    let holders: std::collections::BTreeSet<Address> = reg
        .refs()
        .into_iter()
        .filter_map(|r| match r {
            PoolRef::Singleton { manager, .. } => Some(manager),
            _ => None,
        })
        .collect();
    let holders: Vec<Address> = holders.into_iter().collect();
    let calls: Vec<_> = holders.iter().map(|a| IERC20::balanceOfCall { owner: *a }).collect();
    let balances = call::view_many(ctx, token, &calls, "latest").await?;
    let best = holders.into_iter().zip(balances).filter(|(_, b)| *b >= need).max_by_key(|(_, b)| *b);
    Ok(best.map(|(a, _)| a))
}

/// Пул для пробы и сумма пробы в нём: None — пул глубокий в оба направления, сумма — полная check.probe_usdt (как до
/// решения 393); Some(x) — мелкий пул, где пробный круг проходит на сумме x встречного токена (quote/side_fit.rs).
pub type ProbePool = (Entry, Option<U256>);

pub use super::probe_pools::{probe_pools, probe_pools_with};

/// «Не проверено: пулы монеты ещё загружаются» для экранов. Принимает: окружение, тикер, адрес, причину. Ошибок нет.
pub fn loading_check(
    p: &super::super::pools::listen::Pools,
    ticker: &str,
    addr: Address,
    why: String,
) -> crate::core::types::CoinCheck {
    crate::core::types::CoinCheck {
        venue: p.ctx.venue(),
        asset: crate::core::types::Asset {
            chain: super::asset_chain::of(&p.ctx),
            ticker: ticker.to_string(),
            contract: Some(addr),
        },
        taxes: crate::core::types::CheckState::NotChecked,
        source: super::taxes::SOURCE.into(),
        checked_at: None,
        wait: Some(why),
    }
}

/// Причина ожидания — ядру, если у монеты ещё нет итога (прошла / не прошла) и причина сменилась. Принимает: окружение,
/// прошлое состояние, проверку с NotChecked и причиной. Ошибок нет.
pub async fn note_wait(
    p: &super::super::pools::listen::Pools,
    prev: &Option<crate::core::types::CheckState<crate::core::types::TokenTaxes>>,
    c: crate::core::types::CoinCheck,
) {
    note_wait_doubt(p, prev, c, false, None).await
}

/// Держится ли прежний итог при «не проверено» (чистая логика): «не прошла» — всегда; «прошла» — только без вердикта по
/// пулу (ревью t178, Б1: `doubt` — Outcome::Doubt). Ошибок нет.
pub fn keeps(
    prev: &Option<crate::core::types::CheckState<crate::core::types::TokenTaxes>>,
    doubt: bool,
) -> bool {
    use crate::core::types::CheckState;
    match prev {
        Some(CheckState::Failed { .. }) => true,
        Some(CheckState::Known(_) | CheckState::OneShare(_)) => !doubt,
        _ => false,
    }
}

/// Как note_wait, а при `doubt` (Outcome::Doubt) прежний итог «прошла» заменяется на «не проверено» (keeps).
/// `start` — начало проверки: опоздавшее «сомнение» не пишется (решение 631, check/newest.rs). Ошибок нет.
pub async fn note_wait_doubt(
    p: &super::super::pools::listen::Pools,
    prev: &Option<crate::core::types::CheckState<crate::core::types::TokenTaxes>>,
    c: crate::core::types::CoinCheck,
    doubt: bool,
    start: Option<std::time::Instant>,
) {
    if keeps(prev, doubt) {
        return;
    }
    // Был итог «прошла», снимается — причина могла совпасть с прошлой «не проверено» (её не было: был итог).
    let replacing = matches!(
        prev,
        Some(
            crate::core::types::CheckState::Known(_) | crate::core::types::CheckState::OneShare(_)
        )
    );
    let old = p.checks.coin_of(&c.asset).and_then(|x| x.wait);
    if old == c.wait && !replacing {
        return;
    }
    if let Some(start) = start.filter(|_| doubt) {
        p.checks.tell(&p.out, start, c).await;
    } else {
        p.checks.tell_wait(&p.out, c).await;
    }
}
