//! Файл: venues/bsc_dex/connection_gas.rs
//! Что делает: решение 433 — часть «Газ сети» в «Проверить подключение» площадки DEX: модель газа площадки
//! (dex.gas_mode, send/gas_mode.rs). legacy (BSC) — только название модели, узел не спрашивается. eip1559_l1
//! (Arbitrum) — NodeInterface своего узла (dex.node_interface, node/arb_gas.rs): оценка газа перевода 0 с кошелька
//! пробы на себя — весь газ, часть L2 и L1, baseFee L2. Ответ — описание или точная причина.
//! Решение 435 (433-д): отправка, отмена, котировка и перевод читают dex.gas_mode — не задана или не из списка — ошибка
//! этой части (пометка решения «433 (ревью)» снята: без настройки площадка не котирует и не отправляет). Перед выкладкой
//! — dex.gas_mode = legacy у bsc_dex на живом боте (docs/TASKS.md, «Решение 435»). У eip1559_l1 — ещё цены
//! транзакции типа 2 от baseFee узла: запас send.max_fee_margin_pct и чаевые send.priority_fee_gwei (quote/gas_base.rs).
//! Решение 436 (Б): у eip1559_l1 — ещё минимум цены газа сети с узла (ArbGasInfo.getMinimumGasPrice по адресу
//! dex.arb_gas_info, node/arb_min_gas.rs, блок latest): его берёт канал «Секвенсор Arbitrum»; не задана — ошибка части.
//! Кто вызывает: connection.rs (check).
//! От чего зависит: send/gas_mode.rs, node/arb_gas.rs, node/arb_min_gas.rs, quote/gas_base.rs, wallet/signer.rs (адрес кошелька пробы), ctx.rs.
//! Решение 496: при заданном потолке у legacy узел спрашивается — оценка газа отмены и баланс монеты газа кошелька
//! проверки («хватает на N отмен», cancels_funded).
//! Решение 496: у legacy — потолок цены отмены send.exit_gas_cap_gwei и ступени лестницы числами (ladder_text).
//! Настройки: dex.gas_mode, dex.node_interface, dex.arb_gas_info, send.max_fee_margin_pct, send.tip_mode (решение 437) и
//! настройки режима (send.priority_fee_gwei / send.tip_*) [площадка DEX];
//! узел — bsc.node_http_url.

use alloy_primitives::Bytes;

use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::node::{arb_gas, arb_min_gas};
use super::quote::gas_base;
use super::send::gas_mode::{self, GasMode};
use super::send::tip_mode;
use super::wallet::signer;

/// Проверка модели газа площадки. Принимает: окружение. Возвращает: описание («legacy (gasPrice)», части газа и
/// цены типа 2 и минимум цены газа сети у Arbitrum) или текст причины (dex.gas_mode не задана или не из списка, нет
/// запаса или чаевых, не задана dex.arb_gas_info, кошелька пробы нет, узел не ответил, ответ не по ABI).
pub async fn check(ctx: &Ctx) -> Result<String, String> {
    let run = async {
        match gas_mode::read(ctx)? {
            GasMode::Legacy => GatewayResult::Ok(format!(
                "{}: одна цена gasPrice, legacy-транзакция; {}{}",
                GasMode::Legacy.as_str(),
                ladder_text(ctx)?,
                cancels_funded(ctx).await
            )),
            mode @ (GasMode::Ethereum | GasMode::OpStack) => {
                let block: alloy_primitives::U64 =
                    super::node::rpc::call(ctx, "eth_blockNumber", serde_json::json!([])).await?;
                let block = block.to::<u64>();
                let base = gas_base::fetch(ctx, block).await?;
                let f = gas_base::fees(ctx, base)?;
                let extra = if mode == GasMode::OpStack {
                    let oracle = super::node::op_fees::Oracle::read(ctx)?;
                    let me = signer::address(ctx)?;
                    let gas: alloy_primitives::U64 = super::node::rpc::call(
                        ctx,
                        "eth_estimateGas",
                        serde_json::json!([{"from":me,"to":me},format!("{block:#x}")]),
                    )
                    .await?;
                    let amount = oracle.planned(ctx, block, gas.to()).await?;
                    format!(", L1 и operator fee перевода при лимите длины {amount} wei")
                } else {
                    String::new()
                };
                Ok(format!(
                    "{}: блок {block}, baseFee {base} wei, maxFee {} wei, priority fee {} wei{extra}",
                    mode.as_str(),
                    f.max_fee,
                    f.tip
                ))
            }
            GasMode::Eip1559L1 => {
                // Перевод 0 с кошелька пробы на себя — обычная транзакция без данных.
                let me = signer::address(ctx)?;
                let c = arb_gas::components(ctx, me, me, false, Bytes::new()).await?;
                // Решение 435: цены транзакции от этой baseFee — запас и чаевые заданы (иначе причина).
                let f = gas_base::fees(ctx, c.base_fee)?;
                // Решение 436 (Б): нижний предел цены газа сети — минимум канала секвенсора.
                let min = arb_min_gas::read(ctx, "latest").await?;
                // Решение 437 (3): режим чаевых (fees выше уже проверил его настройки).
                let tips = tip_mode::read(ctx)?.as_str();
                Ok(format!(
                    "{}: перевод — газ {} (L2 {} + L1 {}), baseFee {} wei, оценка цены L1 {} wei; \
                     maxFeePerGas {} wei, чаевые {} wei (send.tip_mode = {tips}); \
                     минимум цены газа сети (ArbGasInfo) {} wei",
                    GasMode::Eip1559L1.as_str(),
                    c.gas_estimate,
                    c.l2_gas(),
                    c.gas_for_l1,
                    c.base_fee,
                    c.l1_base_fee,
                    f.max_fee,
                    f.tip,
                    min
                ))
            }
        }
    };
    run.await.map_err(|e| e.message)
}

/// Что делает: решение 496 — строка «Газ сети» о потолке цены отмены send.exit_gas_cap_gwei: не задан — «цены отмены
/// как раньше»; задан — ступени отмены и предел цены повторной продажи выхода числами (send/ladder.rs) и замечание,
/// если потолок ниже минимума цены газа готовых каналов. Принимает: окружение. Ошибки: настройки лестницы.
fn ladder_text(ctx: &Ctx) -> GatewayResult<String> {
    let Some(l) = super::send::tx::ladder_cfg(ctx)? else {
        return Ok("потолок цены отмены send.exit_gas_cap_gwei не задан — цены отмены и повторной продажи как раньше".into());
    };
    let gwei = |wei: Option<alloy_primitives::U256>| {
        wei.and_then(|w| super::num::to_decimal(w, 9))
            .map_or_else(|| "?".to_string(), |d| d.normalize().to_string())
    };
    let steps: Vec<String> = (1..=l.steps)
        .map(|i| gwei(super::send::ladder::ladder_step(&l, i)))
        .collect();
    let sale = gwei(super::send::ladder::ladder_step(
        &l,
        l.steps.saturating_sub(1),
    ));
    let low = match super::send::planned_floor(ctx) {
        Ok(floor) if floor > l.cap_wei => format!(
            "; ВНИМАНИЕ: потолок ниже минимума цены газа каналов ({} gwei) — отмена пойдёт по минимуму каналов",
            gwei(Some(floor))
        ),
        _ => String::new(),
    };
    Ok(format!(
        "потолок цены отмены {} gwei: ступени отмены {} gwei, дальше повтор той же отмены; повторная продажа выхода — не \
         выше {sale} gwei{low}",
        gwei(Some(l.cap_wei)),
        steps.join(" / ")
    ))
}

/// Что делает: решение 496 — у «Газ сети» при заданном потолке: монета газа кошелька проверки и на сколько отмен по
/// потолку её хватает. Лимит газа отмены — оценка узла для перевода 0 себе с запасом send.gas_limit_margin_pct (как
/// считает отмена, send/cancel.rs); узел спрашивается только при заданном потолке. Принимает: окружение. Возвращает:
/// строку («; …») или пусто — потолок не задан. Ошибок нет: кошелька, оценки или баланса нет — причина в строке.
async fn cancels_funded(ctx: &Ctx) -> String {
    let Ok(Some(l)) = super::send::tx::ladder_cfg(ctx) else {
        return String::new();
    };
    let run = async {
        let me = signer::address(ctx)?;
        let none = alloy_primitives::Bytes::new();
        let gas = super::send::tx::limit(ctx, me, me, &none, alloy_primitives::U256::ZERO).await?;
        let have = super::wallet::balances::bnb(ctx, me).await?;
        let one = l.cap_wei.saturating_mul(alloy_primitives::U256::from(gas));
        GatewayResult::Ok((
            gas,
            have,
            super::num::to_decimal(one, super::num::BNB_DECIMALS),
        ))
    };
    let ticker = super::gas_ticker::sent(ctx).unwrap_or_else(|_| "монеты газа".into());
    match run.await {
        Ok((gas, have, Some(one))) if !one.is_zero() => format!(
            "; кошелёк проверки: {} {ticker}, отмена по потолку — до {} {ticker} (лимит газа {gas}), хватает на {} отмен",
            have.normalize(),
            one.normalize(),
            (have / one).floor()
        ),
        Ok(_) => "; запас на отмены не посчитан: цена отмены не переводится в монету газа".into(),
        Err(e) => format!("; запас монеты газа на отмены не посчитан: {}", e.message),
    }
}
