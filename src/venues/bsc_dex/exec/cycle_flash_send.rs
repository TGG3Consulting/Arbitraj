//! Файл: venues/bsc_dex/exec/cycle_flash_send.rs
//! Что делает: решение 566 (суд «Этап 6 ПРИНЯТ», а — Wrap::Flash) — отправка транзакции цикла займа с теми же чаевыми,
//! что цикл режима кошелька через исполнитель (exec/cycle_exec.rs): газ по модели площадки (cycle_gas), доля прибыли
//! (решение 437 (3), send.tip_mode = profit_share — exec/tip_cycle.rs choose / after), чистая прибыль по газу пробы с
//! чаевыми ≥ dex_dex.min_profit_usd (cycle_steps::funded_net), газ кошелька (И13), бюджет чаевых сделки
//! (gateway/tip_budget.rs ProfitBudget при матрице чаевых) и варианты чаевых канала внутри займа — tip_variants::with_trade
//! → exec/variant_send.rs (Wrap::Flash: тот же flash с tipTo / tipWei — exec/flash/tip.rs); строка попыток nonce —
//! restart_row::scope (Б5). Прибыль кошелька — прирост базы, вход кошелька 0.
//! Кто вызывает: exec/cycle_flash.rs (trade).
//! От чего зависит: closed/cycle.rs (отправка, решение 627), exec/{cycle_gas, cycle_steps, tip_cycle, txs, restart_row, cycle_ref, solidly_gate}.rs,
//! send/tip_variants.rs, gateway/tip_budget.rs, node/rpc.rs.
//! Настройки: risk.min_bnb_balance, dex_dex.min_profit_usd; через вызываемые — send.tip_mode, send.*, channel.*.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::CycleTradeRequest;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::num;
use super::super::quote::Quoting;
use super::super::quote::cycle_cost::Rates;
use super::super::quote::route_calc::Leg;
use super::super::wallet::nonce::Slot;
use super::cycle_flash::Planned;
use super::swap_ctx::SwapCtx;
use super::txs::{Done, Env};
use super::{cycle_gas, cycle_ref, cycle_steps, restart_row, tip_cycle};

/// Итог отправки: исход транзакции, контекст «чем найти», курсы сделки (с газом пополнения, как cycle_exec).
pub type Sent = (GatewayResult<Done>, SwapCtx, Rates);

/// Что делает: отправка цикла займа с чаевыми (см. шапку). Принимает: котировку, окружение, место в очереди, (запрос,
/// ноги, план пробы), (кошелёк, заёмщик, курсы, срок курса для бюджета чаевых). Возвращает: Sent. Ошибки до подачи:
/// QuoteMismatch (ниже порога с газом и чаевыми), InsufficientBalance (И13), настройки, узел.
pub async fn send(
    q: &Quoting,
    env: &Env,
    slot: &Slot,
    (req, legs, p): (&CycleTradeRequest, &[Leg], &Planned),
    (wallet, borrower, r, deadline): (Address, Address, Rates, Option<std::time::Instant>),
) -> GatewayResult<Sent> {
    let ctx = &q.ctx;
    let (base, dec) = (req.cycle.base, legs[0].dec_in);
    let mut fee_quote = q.clone();
    fee_quote.gas = q.gas.for_quote(ctx, &q.heads).await?;
    let bill = cycle_gas::priced(&fee_quote, wallet, (borrower, p.data.clone())).await?;
    let bill = cycle_gas::simulated(&fee_quote, bill, p.gas, 0, 0)?;
    let (bill, tips) = tip_cycle::choose(q, bill, (p.profit, Decimal::ZERO), &r, legs, None).await?;
    let (net, r, _) = cycle_steps::funded_net(&fee_quote, base, (p.profit, Decimal::ZERO), &bill, r, true).await?;
    gas_ok(ctx, wallet, bill.wei()).await?;
    let used: Vec<_> = legs.iter().map(|l| &l.entry).collect();
    let cap = super::solidly_gate::fresh_cap(q, &used).await?;
    let sc = cycle_ref::ctx_flash(wallet, (base, dec), &r, borrower, p.lender.label());
    let tr = cycle_steps::trade_request(ctx, req);
    let budget = (|| {
        use crate::gateway::tip_budget::ProfitBudget;
        if !ctx.settings.matrix_tips_enabled() {
            return None;
        }
        Some(ProfitBudget {
            planned_gross: None,
            rate_capacity_usdt: None,
            profit_usdt: net.checked_mul(r.base_usdt)?,
            min_usdt: ctx.dec("dex_dex.min_profit_usd").ok()?,
            native_usdt: Some(r.bnb_usdt),
            expires: deadline?,
        })
    })();
    let gas_tip = tips.as_ref().map(|t| (t.tip, t.closed));
    let submit = super::super::closed::cycle::send(env, slot, (borrower, p.data.clone(), U256::ZERO), cap, (gas_tip, None), &tr);
    let submit = super::super::send::tip_variants::with_trade(&tr, &sc, submit);
    // Б5: строка попыток nonce — с id сделки, запросом и «чем найти» (cycle_ref с заёмщиком) до подачи.
    let submit = restart_row::scope(tr.clone(), sc.clone(), submit);
    let res = crate::gateway::tip_budget::scope(budget, submit).await;
    tip_cycle::after(env, tips, &res, None);
    Ok((res, sc, r))
}

/// Что делает: И13 — газ кошелька: баланс натива ≥ газ × цена + risk.min_bnb_balance. Ошибки: InsufficientBalance,
/// NotConfigured (risk.min_bnb_balance), узел.
async fn gas_ok(ctx: &Ctx, wallet: Address, gas_wei: U256) -> GatewayResult<()> {
    let have: U256 = rpc::call(ctx, "eth_getBalance", json!([wallet, "latest"])).await?;
    let floor = num::to_units(ctx.dec("risk.min_bnb_balance")?, num::NATIVE_DECIMALS)
        .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "risk.min_bnb_balance не в единицах"))?;
    let need = gas_wei.saturating_add(floor);
    if have < need {
        let why = format!("газа у кошелька мало: {have} wei < газ цикла займа {gas_wei} wei + risk.min_bnb_balance — сделки нет (И13)");
        return Err(ctx.err(ErrorCode::InsufficientBalance, why));
    }
    Ok(())
}
