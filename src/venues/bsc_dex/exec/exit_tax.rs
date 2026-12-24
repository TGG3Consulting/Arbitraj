//! Файл: venues/bsc_dex/exec/exit_tax.rs
//! Что делает: решение 609 — налог монеты при продаже выхода, измеренный по событиям ТОЙ ЖЕ пробы пере-замера (решения
//! 247/248), на том же блоке и без новых запросов: 1 − дошло до первого пула / продано. По нему ядро отличает скрытый
//! налог (монета закрывается) от движения цены (не закрывается) — core/exit_gap.rs.
//! Продано — сумма вызова продажи: монеты с отражением пишут в Transfer уже сумму ПОСЛЕ налога (PIG, SMARS —
//! docs/notes/reflection-facts-2026-11-10.md, раздел 1), по одному Transfer их налог был бы 0. Событие больше суммы
//! вызова — берётся событие; возврат кошельку вычитается.
//! Дошло — у пула со своим адресом вход из его события Swap (V2: amountIn — прирост баланса пары; V3: положительная
//! дельта) — ему верим и при расхождении с Transfer; события нет или оно неоднозначно — Transfer монеты на адрес пула.
//! У менеджеров (Uniswap V4 — PoolManager, Infinity — Vault) — Transfer на менеджер: settle засчитывает только прирост
//! его баланса, недоплата откатывает обмен (contracts/ArbExecutor.sol _singletonCb).
//! Крючок с правом менять дельты (before/afterSwapReturnDelta) забирает долю уже ИЗ менеджера — Transfer её не видит
//! (запись hooked.json: крючок взял 3 % входа, менеджеру пришло всё). Такой первый пул — налог не измерен, решение 248.
//! Чужие обмены в той же транзакции не считаются: монета с авто-ликвидностью (SMARS) при продаже сама меняет накопленное в
//! той же паре — берутся только Swap, вызванные нашим роутером / исполнителем, и Transfer от кошелька или от них.
//! У исполнителя вход в пул — после его собственного получения: налог на обоих переводах виден целиком.
//! Кто вызывает: exec/ur_remeasure.rs, exec/executor/remeasure.rs.
//! От чего зависит: check/simulate.rs (SimLog), pools/{abi_v2v3, hooks, key, registry}.rs, node/abi (Transfer), ctx.rs.
//! Настройки: dex.vault [DEX] (Infinity).

use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, I256, U256};
use rust_decimal::Decimal;

use crate::core::types::{HookInfo, PoolRef};

use super::super::check::simulate::SimLog;
use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::pools::abi_v2v3::{IPancakeV3Pool, IUniswapV3Pool, IV2Pair};
use super::super::pools::hooks;
use super::super::pools::key::PoolKey;
use super::super::pools::registry::Entry;
use super::executor::call::ExecCall;

/// Налог продажи через Universal Router, %. Принимает: окружение, пулы маршрута, монету, (кошелёк, роутер), сумму
/// продажи (единицы монеты), события вызова execute. None — не измерен (вход первого пула не прочитан). Ошибок нет.
pub fn of_route(
    ctx: &Ctx,
    entries: &[&Entry],
    coin: Option<Address>,
    who: (Address, Address),
    sold: Option<U256>,
    logs: &[SimLog],
) -> Option<Decimal> {
    let coin = coin?;
    // Монета сделки входит только в первый пул доли: дальше по пути её нет.
    let first = entries
        .iter()
        .filter(|e| e.pool.token0 == coin || e.pool.token1 == coin);
    let at = first
        .map(|e| (!skims(e.pool.hooks.as_ref())).then(|| holder(ctx, e))?)
        .collect::<Option<Vec<_>>>()?;
    pct(logs, coin, who, sold?, &at)
}

/// То же у исполнителя: первые пулы — шаги, берущие монету продажи (у менеджеров адрес шага — PoolManager / Vault).
pub fn of_call(c: &ExecCall, wallet: Address, logs: &[SimLog]) -> Option<Decimal> {
    let first = c.steps.iter().filter(|s| s.tokenIn == c.token_in);
    let at = first
        .map(|s| {
            let key = MANAGED.contains(&s.kind).then(|| PoolKey::read(&s.data));
            let fine = match key {
                Some(k) => !skims(Some(&hooks::info(&k?))),
                None => true,
            };
            fine.then_some(s.pool)
        })
        .collect::<Option<Vec<_>>>()?;
    pct(logs, c.token_in, (wallet, c.executor), c.amount_in, &at)
}

/// Виды шагов менеджера у исполнителя: UNI_V4, INF_CL, INF_BIN (contracts/ArbExecutor.sol); данные шага — ключ пула.
const MANAGED: [u8; 3] = [19, 20, 21];

/// Может ли крючок забрать часть входа или выхода из менеджера (права менять дельты). Ошибок нет.
fn skims(h: Option<&HookInfo>) -> bool {
    h.is_some_and(|h| h.before_swap_returns_delta || h.after_swap_returns_delta)
}

/// Куда пул принимает вход: Infinity — Vault, остальные — адрес пула или менеджера. None — Vault не задан.
fn holder(ctx: &Ctx, e: &Entry) -> Option<Address> {
    match (&e.pool.reference, &e.key) {
        (PoolRef::Singleton { .. }, Some(PoolKey::Infinity(_))) => {
            ctx.dex_addr("dex.vault", e.family.id).ok()
        }
        (r, _) => Some(r.address()),
    }
}

/// Налог, %: 1 − дошло до первых пулов / продано (дошло больше — 0). Принимает: события, монету, (кошелёк, кто
/// вызывает пул), сумму вызова, адреса первых пулов. None — пулов нет, вход хотя бы одного не прочитан, продано 0. Ошибок нет.
pub fn pct(
    logs: &[SimLog],
    coin: Address,
    (wallet, caller): (Address, Address),
    sold: U256,
    at: &[Address],
) -> Option<Decimal> {
    let mut at = at.to_vec();
    at.sort();
    at.dedup();
    if at.is_empty() {
        return None;
    }
    let mut got = U256::ZERO;
    for pool in at {
        let sent = |from| moved(logs, coin, Some(from), Some(pool));
        let input = swapped(logs, pool, caller)
            .or_else(|| sent(wallet).checked_add(sent(caller)))
            .filter(|x| !x.is_zero())?;
        got = got.checked_add(input)?;
    }
    let paid = sold
        .max(moved(logs, coin, Some(wallet), None))
        .checked_sub(moved(logs, coin, None, Some(wallet)))
        .filter(|x| !x.is_zero())?;
    // Доля в миллионных процента (6 знаков): целые числа, без потери на 18 decimals.
    let lost = paid
        .saturating_sub(got)
        .checked_mul(U256::from(100_000_000u64))?
        / paid;
    Some(Decimal::new(i64::try_from(lost).ok()?, 6).normalize())
}

/// Вход пула по его событиям Swap (V2, V3 PancakeSwap и Uniswap), вызванным `caller` (sender события). None — таких
/// событий нет или вход неоднозначен.
fn swapped(logs: &[SimLog], pool: Address, caller: Address) -> Option<U256> {
    let mut sum = None;
    let ours = |l: &&SimLog| l.address == pool && l.topics.get(1) == Some(&caller.into_word());
    for l in logs.iter().filter(ours) {
        let topics = || l.topics.iter().copied();
        let input = if l.topics[0] == IV2Pair::Swap::SIGNATURE_HASH {
            let s = IV2Pair::Swap::decode_raw_log(topics(), &l.data).ok()?;
            match (s.amount0In.is_zero(), s.amount1In.is_zero()) {
                (false, true) => s.amount0In,
                (true, false) => s.amount1In,
                _ => return None,
            }
        } else if l.topics[0] == IPancakeV3Pool::Swap::SIGNATURE_HASH {
            let s = IPancakeV3Pool::Swap::decode_raw_log(topics(), &l.data).ok()?;
            positive(s.amount0, s.amount1)?
        } else if l.topics[0] == IUniswapV3Pool::Swap::SIGNATURE_HASH {
            let s = IUniswapV3Pool::Swap::decode_raw_log(topics(), &l.data).ok()?;
            positive(s.amount0, s.amount1)?
        } else {
            continue;
        };
        sum = Some(sum.unwrap_or(U256::ZERO).checked_add(input)?);
    }
    sum
}

/// Вход V3: одна дельта пула положительна, другая — нет. Ошибок нет.
fn positive(a: I256, b: I256) -> Option<U256> {
    match (a.is_positive(), b.is_positive()) {
        (true, false) => Some(a.into_raw()),
        (false, true) => Some(b.into_raw()),
        _ => None,
    }
}

/// Сумма Transfer монеты: «от кого» и/или «кому» (None — любой). Ошибок нет.
fn moved(logs: &[SimLog], coin: Address, from: Option<Address>, to: Option<Address>) -> U256 {
    logs.iter()
        .filter(|l| l.address == coin)
        .filter_map(|l| IERC20::Transfer::decode_raw_log(l.topics.iter().copied(), &l.data).ok())
        .filter(|t| from.is_none_or(|f| t.from == f) && to.is_none_or(|x| t.to == x))
        .fold(U256::ZERO, |sum, t| sum.saturating_add(t.value))
}
