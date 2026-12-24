//! Файл: venues/bsc_dex/check/router_swap.rs
//! Что делает: решение 625 (К31) — симуляция обмена через dex.router с кошелька (вынесено из quoter_fee_router.rs). Восемь вызовов —
//! это семь вызовов quote/v2_pair_calls.rs, где вход получает кошелёк, а вместо шага исполнителя стоят approve роутеру и обмен
//! роутера форка (exec/fork_swap.rs swap_data — та же calldata, что у сделки). Разбор — тот же judge: отдала ли пара не меньше
//! формулы V2 с комиссией записи. Кошелёк — выдуманный адрес без кода и денег, вход даёт сама пара; транзакций нет.
//! Кто вызывает: check/quoter_fee_router.rs (swap), тесты (build, judged).
//! От чего зависит: check/{simulate, quoter_fee_pair, probe_calls}.rs, quote/{v2_pair_calls, v2_pair_quote, v2_pair_sim}.rs,
//! exec/fork_swap.rs. Настройки: dex.quoter_max_diff_pct [bsc_dex].

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use super::super::ctx::Ctx;
use super::super::exec::fork_swap;
use super::super::pools::registry::Entry;
use super::super::quote::v2_pair_sim::{self, Sim};
use super::super::quote::{v2_pair_calls, v2_pair_quote};
use super::probe_calls;
use super::quoter_fee_pair::{NO_NODE, UNBUILT};
use super::simulate::{self, Call, CallResult};

/// Место шага исполнителя в семи вызовах прямого обмена; здесь — approve, за ним обмен роутера.
const STEP: usize = 5;

/// Восемь вызовов обмена через роутер (см. шапку). Принимает: пару, токены входа и выхода, сумму, роутер и кошелёк.
/// Ошибки (текст): вызовы не кодируются.
pub fn build(
    pair: Address,
    (token_in, token_out): (Address, Address),
    amount: U256,
    (router, wallet): (Address, Address),
) -> Result<Vec<Call>, String> {
    let mut list = v2_pair_calls::build(pair, (token_in, token_out), 0, amount, (wallet, wallet))?;
    let path = [token_in, token_out];
    // Срок и минимум — не настройки: симуляция одна, в сеть ничего не уходит; отданное парой проверяет judge.
    let step = [
        probe_calls::approve(wallet, token_in, router, amount),
        Call {
            from: wallet,
            to: router,
            input: fork_swap::swap_data(amount, U256::from(1u8), &path, wallet, U256::MAX),
        },
    ];
    drop(list.splice(STEP..=STEP, step));
    Ok(list)
}

/// Разбор восьми итогов (чистая). Принимает: итоги, вход — token0 ли, сумму, дробь комиссии, допуск, %. Возвращает: итог
/// judge и прошёл ли обмен именно в этой паре (роутер не откатился, резервы пары сдвинулись). Ошибок нет.
pub fn judged(
    mut r: Vec<CallResult>,
    zero_in: bool,
    amount: U256,
    fee: (U256, U256),
    limit: Decimal,
) -> (Sim, bool) {
    if r.len() != v2_pair_calls::CALLS + 1 {
        return (Sim::Prep(format!("итогов симуляции {}", r.len())), false);
    }
    let approve = r.remove(STEP);
    if !approve.ok() {
        return (Sim::Prep(format!("approve: {}", approve.why())), false);
    }
    // Два слова резервов; третье — время последнего обмена.
    let reserves = |c: &CallResult| c.return_data.get(..64).map(<[u8]>::to_vec);
    let moved = reserves(&r[3]).is_some() && reserves(&r[3]) != reserves(&r[6]);
    let passed = r[STEP].ok() && moved;
    (v2_pair_sim::judge(&r, zero_in, amount, fee, limit), passed)
}

/// Обмен через роутер на блоке. Ошибки: слова исхода и текст (не собрано, узел).
pub(super) async fn swap(
    ctx: &Ctx,
    e: &Entry,
    block: u64,
    (token_in, amount): (Address, U256),
    router: Address,
) -> Result<(Sim, bool), (&'static str, String)> {
    let zero_in = token_in == e.pool.token0;
    let token_out = if zero_in {
        e.pool.token1
    } else {
        e.pool.token0
    };
    let unbuilt = |w: String| (UNBUILT, w);
    let pair = v2_pair_quote::pair(ctx, e).map_err(|e| unbuilt(e.message))?;
    let (_, ratio) = v2_pair_quote::fee(ctx, e, token_in).map_err(|e| unbuilt(e.message))?;
    let limit = ctx
        .dec("dex.quoter_max_diff_pct")
        .map_err(|e| unbuilt(e.message))?;
    let who = (router, v2_pair_quote::owner());
    let calls = build(pair, (token_in, token_out), amount, who).map_err(unbuilt)?;
    let r = simulate::run_with(ctx, &calls, &[], &[], block)
        .await
        .map_err(|e| (NO_NODE, e.message))?;
    Ok(judged(r, zero_in, amount, ratio, limit))
}
