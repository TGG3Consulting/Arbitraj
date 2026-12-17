//! Файл: venues/bsc_dex/exec/cycle_flash.rs
//! Что делает: решение 566 (проект 4.9, автомат 5.1 S4–S7; И1, И5, И7, И12, И13, К6, Б5) — сделка цикла DEX ↔ DEX в
//! режиме займа ОДНОЙ транзакцией заёмщика FlashCycle кошелька: место в очереди nonce → сверка заёмщика (кэш-карта,
//! flash/onchain.rs ensure) → книга кредиторов на голове (quote/flash_book.rs) → выбор (quote/flash_pick.rs; только
//! кредиторы, принятые записью живой симуляции сети — review-1: проба Aave / Morpho обязательна до первой отправки) →
//! execCall теми же шагами, что режим кошелька (cycle_steps::exec_steps: minOut исполнителя = займ + комиссия), minProfit
//! заёмщика = граница ядра − займ − комиссия (в базе, Т1) → проба eth_simulateV1 вызова flash от кошелька поверх блока
//! сборки (откат у кредитора — следующий кредитор, один раз на кредитора, F7; прибыль по событию CycleDone пробы) →
//! чистая прибыль по газу пробы ≥ dex_dex.min_profit_usd → газ кошелька (И13: баланс натива ≥ газ × цена +
//! risk.min_bnb_balance) → одна транзакция txs::send_tipped внутри restart_row::scope (Б5: строка попыток nonce несёт
//! id сделки, запрос и «чем найти» с заёмщиком — выяснение после перезапуска) → факт по CycleDone нашего заёмщика
//! (exec/flash_fact.rs). Деньги кошелька не трогаются, кроме газа (И12): баланс базы не проверяется. Повторов нет.
//! Кто вызывает: exec/cycle_trade.rs (форма Flash), exec/cycle_dry_flash.rs (plan — сухая).
//! От чего зависит: exec/flash/{mod, abi, onchain, deploy_gate}.rs, exec/{cycle_steps, cycle_gas, cycle_exec (below),
//! cycle_ref, flash_fact, txs, restart_row, solidly_gate, result}.rs, exec/executor/{call, callback_at}.rs,
//! quote/{flash_book, flash_pick}.rs, check/simulate.rs, node/rpc.rs.
//! Настройки: dex_dex.lenders, risk.min_bnb_balance, dex_dex.min_profit_usd, dex.deadline_s; через вызываемые — send.*.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, LogData, U256};
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{CycleTradeRequest, CycleTradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::check::simulate::{self, Base, Call, Override};
use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::num;
use super::super::quote::cycle_cost::Rates;
use super::super::quote::route_calc::Leg;
use super::super::quote::{Quoting, flash_book, flash_pick};
use super::super::wallet::nonce::Nonces;
use super::executor::{call, callback_at};
use super::flash::abi::FlashCycle;
use super::flash::{self, Lender, deploy_gate, onchain};
use super::txs::{self, Env};
use super::{cycle_gas, cycle_ref, cycle_steps, flash_fact, restart_row};

/// Собранный вызов flash и итог его пробы.
pub struct Planned {
    /// Данные транзакции flash(...).
    pub data: Bytes,
    pub lender: Lender,
    /// Комиссия займа (база).
    pub fee: Decimal,
    /// Прибыль кошелька по пробе (CycleDone.profit, база) и газ пробы.
    pub profit: Decimal,
    pub gas: u64,
    /// Блок сборки (номер, время).
    pub at: (u64, u64),
}

/// Что делает: S4–S6 — книга на голове, выбор кредитора, сборка и проба (см. шапку). Принимает: котировку, запрос,
/// свежие ноги, (кошелёк, заёмщик, исполнитель заёмщика), подмены кода (сухая сделка до развёртывания; пусто — живая),
/// только кредиторы с записью (живая — да). Ошибки: NoRoute (нет кредитора / все пробы откатились — причины), QuoteMismatch
/// (ниже границы, комиссия съела границу), BadResponse, узел.
pub async fn plan(
    q: &Quoting,
    req: &CycleTradeRequest,
    legs: &[Leg],
    (wallet, borrower, executor): (Address, Address, Address),
    (over, live): (&[Override], bool),
) -> GatewayResult<Planned> {
    let ctx = &q.ctx;
    let (base, dec) = (req.cycle.base, legs[0].dec_in);
    let amount = cycle_steps::units(ctx, req.input, dec)?;
    let (at, now) = q.heads.at(ctx).await?;
    let mut book = flash_book::read(ctx, &flash::lenders(ctx)?, base, at).await?;
    if live {
        for (l, o) in &mut book {
            if o.is_ok() && !deploy_gate::lender_proven(ctx, &l.label()) {
                *o = Err("не принят записью живой симуляции flash_v1 сети (проба до первой отправки — review-1)".into());
            }
        }
    }
    let busy = flash_pick::busy(ctx, legs);
    let mut tried: Vec<Lender> = Vec::new();
    let mut fails: Vec<String> = Vec::new();
    loop {
        let p = match flash_pick::pick(&book, amount, &busy, &tried) {
            Ok(p) => p,
            Err(w) if fails.is_empty() => return Err(ctx.err(ErrorCode::NoRoute, w)),
            Err(_) => return Err(ctx.err(ErrorCode::NoRoute, format!("проба займа откатилась: {}", fails.join("; ")))),
        };
        let fee = num::to_decimal(p.fee, dec).ok_or_else(|| ctx.err(ErrorCode::BadResponse, "комиссия займа не в Decimal"))?;
        let (steps, expected) = cycle_steps::exec_steps(ctx, legs, req.input, req.input + fee)?;
        super::cycle_exec::below(ctx, expected, req.min_out)?;
        let c = call::build(ctx, &[steps], executor, now)?;
        let floor = req.min_out - req.input - fee;
        if floor < Decimal::ZERO {
            let why = format!("комиссия займа {fee} у {} больше заложенной ядром — сделки нет", p.lender.label());
            return Err(ctx.err(ErrorCode::QuoteMismatch, why));
        }
        let loan = FlashCycle::Loan {
            kind: p.lender.kind as u8,
            lender: p.lender.address,
            token: base,
            amount,
            maxFee: p.fee,
            deadline: c.deadline,
        };
        let data = Bytes::from(
            FlashCycle::flashCall {
                l: loan,
                execCall: c.data(),
                minProfit: cycle_steps::units(ctx, floor, dec)?,
                tipTo: Address::ZERO,
                tipWei: U256::ZERO,
            }
            .abi_encode(),
        );
        let sim = Call { from: wallet, to: borrower, input: data.clone() };
        let res = simulate::run_with(ctx, &[sim], &[], over, Base::for_ctx(ctx, at, now)?).await?;
        let r = res.first().ok_or_else(|| ctx.err(ErrorCode::BadResponse, "eth_simulateV1: нет итога вызова"))?;
        let done = r.ok().then(|| {
            r.logs.iter().filter(|l| l.address == borrower).find_map(|l| {
                let ld = LogData::new_unchecked(l.topics.clone(), l.data.clone());
                flash_fact::done_of(&ld, base)
            })
        });
        match done.flatten() {
            Some((_, _, profit)) => {
                let profit = num::to_decimal(profit, dec).ok_or_else(|| ctx.err(ErrorCode::BadResponse, "прибыль пробы не в Decimal"))?;
                return Ok(Planned { data, lender: p.lender, fee, profit, gas: r.gas_used.to::<u64>(), at: (at, now) });
            }
            None => {
                // F7: откат у кредитора (повторный вход, AlreadyUnlocked, шаг через модуль) — следующий кредитор, один раз.
                fails.push(format!("{} — {}", p.lender.label(), if r.ok() { "нет события CycleDone".into() } else { r.why() }));
                tried.push(p.lender);
            }
        }
    }
}

/// Что делает: сделка цикла займа (см. шапку). Принимает: котировку, окружение отправки, очередь кошелька, запрос,
/// свежие ноги, (заёмщик, его исполнитель, курсы). Ошибки: как plan; InvalidAddress (заёмщик не сверен), NoRoute
/// (режим сменился — исполнитель заёмщика другой), InsufficientBalance (газа мало — И13), каналы, узел, SwapReverted /
/// TxNotIncluded / OutcomeUnknown (с фактом и «чем найти»).
pub async fn trade(
    q: &Quoting,
    env: &Env,
    nonces: &Nonces,
    req: &CycleTradeRequest,
    legs: Vec<Leg>,
    (borrower, executor, r): (Address, Address, Rates),
) -> GatewayResult<CycleTradeResult> {
    let ctx = &q.ctx;
    let (base, dec) = (req.cycle.base, legs[0].dec_in);
    let tr = cycle_steps::trade_request(ctx, req);
    let slot = nonces.acquire(ctx).await?;
    let wallet = slot.from;
    let (x, version) = onchain::ensure(ctx, borrower, wallet).await?;
    if x != executor {
        return Err(ctx.err(ErrorCode::NoRoute, "режим сменился — пересчёт: исполнитель заёмщика в сети другой"));
    }
    if let Some(why) = legs.iter().find_map(|l| callback_at::missing_at(ctx, l.entry.family, version)) {
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    let p = plan(q, req, &legs, (wallet, borrower, executor), (&[], true)).await?;
    let mut fee_quote = q.clone();
    fee_quote.gas = q.gas.for_quote(ctx, &q.heads).await?;
    let bill = cycle_gas::priced(&fee_quote, wallet, (borrower, p.data.clone())).await?;
    let bill = cycle_gas::simulated(&fee_quote, bill, p.gas, 0, 0)?;
    // Прибыль кошелька — прирост базы (вход кошелька 0): чистая = прибыль − газ − чаевые ≥ порога (как режим кошелька).
    cycle_steps::net_check(ctx, (p.profit, Decimal::ZERO), &bill, &r, true).await?;
    gas_ok(ctx, wallet, bill.wei()).await?;
    let used: Vec<_> = legs.iter().map(|l| &l.entry).collect();
    let cap = super::solidly_gate::fresh_cap(q, &used).await?;
    let sc = cycle_ref::ctx_flash(wallet, (base, dec), &r, borrower, p.lender.label());
    let submit = txs::send_tipped(env, &slot, (borrower, p.data, U256::ZERO), true, None, cap, (None, None));
    // Б5: строка попыток nonce — с id сделки, запросом и «чем найти» (cycle_ref с заёмщиком) до подачи.
    let d = restart_row::scope(tr.clone(), sc.clone(), submit).await.map_err(|e| sc.attach(e))?;
    drop(slot);
    let receipt = d.receipt.clone();
    let t = super::result::result(ctx, tr, d, wallet, (base, base), (dec, dec), &[]).map_err(|e| sc.attach(e))?;
    let f = sc.cycle.as_ref().and_then(|c| c.flash.clone()).ok_or_else(|| ctx.err(ErrorCode::Internal, "нет заёмщика в «чем найти»"))?;
    let Some(rc) = receipt else {
        let e = ctx.err(ErrorCode::OutcomeUnknown, "цикл займа в блоке, но квитанции нет — исход проверяет человек");
        return Err(sc.attach(match t.chain.clone() { Some(c) => e.with_tx(c), None => e }));
    };
    flash_fact::apply(ctx, t, &rc, (wallet, base, dec), &f, &r).map_err(|e| sc.attach(e))
}

/// Что делает: И13 — газ кошелька: баланс натива ≥ газ × цена + risk.min_bnb_balance. Ошибки: InsufficientBalance,
/// NotConfigured (risk.min_bnb_balance), узел.
async fn gas_ok(ctx: &Ctx, wallet: Address, gas_wei: U256) -> GatewayResult<()> {
    let have: U256 = rpc::call(ctx, "eth_getBalance", json!([wallet, "latest"])).await?;
    let floor = num::to_units(ctx.dec("risk.min_bnb_balance")?, num::NATIVE_DECIMALS)
        .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "risk.min_bnb_balance не в единицах"))?;
    let need = gas_wei.saturating_add(floor);
    if have < need {
        let why = format!(
            "газа у кошелька мало: {have} wei < газ цикла займа {gas_wei} wei + risk.min_bnb_balance — сделки нет (И13)"
        );
        return Err(ctx.err(ErrorCode::InsufficientBalance, why));
    }
    Ok(())
}
