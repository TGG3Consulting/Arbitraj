//! Файл: venues/bsc_dex/exec/cycle_dry_flash.rs
//! Что делает: решение 566 (проект 4.9 «Сухая сделка») — «Сухая сделка DEX» цикла режима займа (сигнал с cycle.flash):
//! та же сборка и проба, что у сделки (exec/cycle_flash.rs plan: книга кредиторов на голове, выбор, execCall, minProfit,
//! eth_simulateV1 вызова flash от кошелька). Заёмщик: развёрнутый и допущенный у кошелька — по его адресу (режим «как
//! сделка»); иначе (или режим «через исполнитель») — код заёмщика и исполнителя подставляются подменой состояния
//! (state override, как VirtualQuoter / exec/executor/dry.rs) на будущий адрес развёртывания кошелёк.create(nonce),
//! исполнитель — заёмщик.create(1) (у v6 — и движок исполнитель.create(1)). Баланс кошелька подставлять не нужно (займ).
//! Кредиторы — все строки dex_dex.lenders (сухая сделка — способ проверить кредитора до записи живой симуляции).
//! Ничего не подписывает и не отправляет.
//! Кто вызывает: venue.rs (dex_dry_cycle при cycle.flash).
//! От чего зависит: exec/cycle_flash.rs, exec/flash/code.rs, exec/executor/{code, deploy}.rs, quote/{cycle_legs,
//! cycle_cost}.rs, wallet/signer.rs.
//! Настройки: через вызываемые — dex_dex.lenders, dex.executor_deploy_version, dex.native_wrapped, dex_dex.min_profit_usd.

use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;

use crate::core::types::{Asset, CycleTradeRequest, DexDrySwap, DrySwapPool, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::check::simulate::Override;
use super::super::ctx::Ctx;
use super::super::quote::{Quoting, cycle_cost, cycle_legs};
use super::super::wallet::signer;
use super::executor::code::{self as exec_code, Version};
use super::flash::code;

/// Что делает: сухая сделка цикла займа. Принимает: котировку, запрос ядра, virtual — подставить код заёмщика даже при
/// развёрнутом. Возвращает: итог (отказ — причиной). Ошибок нет.
pub async fn run(q: &Quoting, req: CycleTradeRequest, virtual_code: bool) -> DexDrySwap {
    let chain = q.ctx.text("dex.chain").ok().filter(|c| !c.trim().is_empty()).map(crate::core::types::chain::ChainId);
    let asset = Asset { chain, ticker: req.cycle.base_ticker.clone(), contract: Some(req.cycle.base) };
    let mut r = DexDrySwap::new(q.ctx.venue(), asset, Side::Sell, Decimal::ZERO);
    r.qty = Some(req.input);
    r.out_symbol = Some(req.cycle.base_ticker.clone());
    r.min_out = Some(req.min_out);
    r.pools = req
        .cycle
        .hops
        .iter()
        .map(|h| DrySwapPool { dex: h.family.clone(), kind: h.kind, pool: h.pool.clone(), leg: 0 })
        .collect();
    r.notes.push("цикл займа: вход — займ у кредитора, «выход по симуляции» = займ + комиссия + прибыль кошелька".into());
    if let Err(e) = fill(q, &req, virtual_code, &mut r).await {
        r.reason = Some(e.message);
    }
    r
}

/// Тело run. Ошибки: любая на пути — становится причиной.
async fn fill(q: &Quoting, req: &CycleTradeRequest, virtual_code: bool, r: &mut DexDrySwap) -> GatewayResult<()> {
    let ctx = &q.ctx;
    let wallet = signer::address(ctx)?;
    let (mut legs, _) = cycle_legs::fresh(q, &req.cycle).await?;
    super::cycle_trade::open(&mut legs);
    let rates = cycle_cost::rates(q, req.cycle.base).await?;
    r.usdt = req.input * rates.base_usdt;
    let (b, x, over, form) = match ctx.borrower().filter(|_| !virtual_code) {
        Some((b, x, _)) => (b, x, Vec::new(), format!("цикл: займ через заёмщик {b:#x}")),
        None => {
            let (b, x, over) = virtual_borrower(ctx, wallet).await?;
            (b, x, over, format!("цикл займа: код заёмщика подставлен по адресу {b:#x}"))
        }
    };
    r.form = Some(form);
    let p = super::cycle_flash::plan(q, req, &legs, (wallet, b, x), (&over, false)).await?;
    r.block = Some(p.at.0);
    r.gas_swap = Some(p.gas);
    r.sim_out = Some(req.input + p.fee + p.profit);
    r.notes.push(format!(
        "кредитор {}, комиссия {} {t}, прибыль кошелька по пробе {} {t} (≈ {} {}), газ {} ед.",
        p.lender.label(),
        p.fee,
        p.profit,
        (p.profit * rates.base_usdt).round_dp(6),
        super::super::place_label::quote(ctx),
        p.gas,
        t = req.cycle.base_ticker
    ));
    r.ok = true;
    Ok(())
}

/// Что делает: подмена кода заёмщика (слот 0 — кошелёк, слот 1 — исполнитель) и исполнителя версии
/// dex.executor_deploy_version (владелец — заёмщик, обёртка — dex.native_wrapped; у v6 — движок) на будущих адресах.
/// Возвращает: (заёмщик, исполнитель, подмены). Ошибки: Internal (артефакты), NotConfigured, узел.
async fn virtual_borrower(ctx: &Ctx, wallet: Address) -> GatewayResult<(Address, Address, Vec<Override>)> {
    let internal = |w: String| ctx.err(ErrorCode::Internal, w);
    let nonce = super::executor::deploy::next_nonce(ctx, wallet).await?;
    let b = wallet.create(nonce);
    let x = b.create(1);
    let (s_owner, s_exec) = code::slots().map_err(internal)?;
    let mut over = vec![Override {
        address: b,
        code: code::runtime().map_err(internal)?,
        state: vec![(s_owner, wallet.into_word()), (s_exec, x.into_word())],
        diff: false,
    }];
    let version = exec_code::deploy_version(ctx).map_err(internal)?;
    let mut state = vec![(exec_code::owner_slot().map_err(internal)?, b.into_word())];
    if let Ok(w) = ctx.addr("dex.native_wrapped") {
        state.push((exec_code::wnative_slot().map_err(internal)?, w.into_word()));
    }
    if matches!(version, Version::V6 | Version::V7) {
        let engine = x.create(1);
        state.push((B256::from(alloy_primitives::U256::from(2)), engine.into_word()));
        over.push(Override { address: engine, code: exec_code::engine_v6().map_err(internal)?, state: Vec::new(), diff: false });
    }
    // Решение 584 (Б): модуль v7 — второй CREATE исполнителя заёмщика, слот native4.
    if version == Version::V7 {
        let module = x.create(2);
        state.push((super::executor::code_v7::module_slot(), module.into_word()));
        over.push(Override { address: module, code: super::executor::code_v7::module().map_err(internal)?, state: Vec::new(), diff: false });
    }
    over.push(Override { address: x, code: exec_code::runtime_of(version).map_err(internal)?, state, diff: false });
    Ok((b, x, over))
}
