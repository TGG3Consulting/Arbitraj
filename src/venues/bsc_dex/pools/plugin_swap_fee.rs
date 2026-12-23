//! Файл: venues/bsc_dex/pools/plugin_swap_fee.rs
//! Что делает: решение 593 — комиссия обмена пула Algebra Integral 1.2 с плагином из реестра (dex.kind
//! algebra_integral_base_plugin_v1_2, Thirdfy) — та, что ставит сам beforeSwap, а не fee(). Плагин 1.2 отвечает
//! overrideFee = 0 и записывает комиссию в пул (setFee) до обмена: fee() между обменами считает волатильность без новой
//! точки оракула и расходится (запись R-B, пул 0xb1467649…7716: fee() 12842, обмен — 14902).
//! Одна eth_simulateV1 на блоке чтения: fee() пула, getCurrentFee() плагина, beforeSwap от имени пула (отправитель —
//! исполнитель кошелька, как в обмене), globalState. Комиссия — overrideFee ответа, а при 0 — lastFee после beforeSwap;
//! плюс pluginFee. Запрос один и заменяет прежние два (fee, getCurrentFee): перед ордером запросов не больше.
//! Нет ответа или он не по форме — ошибка с причиной: пул не котируется, тихой замены на fee() нет.
//! Кто вызывает: pools/base_plugin_v1.rs checked (чтение пула и ворота exec/solidly_gate.rs).
//! От чего зависит: node/rpc.rs, pools/{abi_algebra_integral, base_plugin_direct}.rs, ctx.rs (exec_info).
//! Настройки: нет.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U64};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::abi_algebra_integral::IAlgebraIntegralPool as Pool;
use super::base_plugin_direct::IDirectPlugin;
use super::nami_batch::Request;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

alloy::sol! {
    function getCurrentFee() external view returns(uint16);
}

const PROBE: &str = "Algebra Integral 1.2, проба beforeSwap";

/// Комиссии пула на блоке чтения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    /// fee() пула и getCurrentFee() плагина до обмена — для сверки привязки.
    pub view: u16,
    pub projected: u16,
    /// Комиссия, которую возьмёт обмен.
    pub swap: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    parent_hash: B256,
    calls: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    status: U64,
    #[serde(default)]
    return_data: Bytes,
}

/// Отказ пробы с причиной. Ошибок нет.
fn bad(ctx: &Ctx, why: &str) -> GatewayError {
    ctx.err(ErrorCode::BadResponse, format!("{PROBE}: {why}"))
}

/// Ошибка узла на запрос пробы (метода нет, предел, связь): код прежний, впереди — чем пул не котируется. Ошибок нет.
fn failed(mut err: GatewayError) -> GatewayError {
    err.message = format!(
        "{PROBE}: узел не ответил на eth_simulateV1 — комиссия обмена неизвестна ({})",
        err.message
    );
    err
}

/// Что делает: вызов beforeSwap. Принимает: отправителя обмена, направление, сумму. Возвращает: данные. Ошибок нет.
pub fn before(sender: Address, zero_to_one: bool, amount: alloy_primitives::I256) -> Bytes {
    IDirectPlugin::beforeSwapCall {
        sender,
        recipient: sender,
        zeroToOne: zero_to_one,
        amount,
        limit: Default::default(),
        prepaid: false,
        data: Bytes::new(),
    }
    .abi_encode()
    .into()
}

/// Что делает: запрос пробы для пачки чтения пула. Принимает: окружение, блок (селектор), пул, плагин. Возвращает:
/// (метод, параметры). Отправитель — исполнитель кошелька; нет его — сам пул. Ошибок нет.
pub(super) fn request(ctx: &Ctx, tag: &Value, pool: Address, plugin: Address) -> Request {
    let sender = ctx.exec_info().map_or(pool, |(x, _)| x);
    let calls = json!([
        {"to": pool, "data": Bytes::from(Pool::feeCall {}.abi_encode())},
        {"to": plugin, "data": Bytes::from(getCurrentFeeCall {}.abi_encode())},
        {"from": pool, "to": plugin, "data": before(sender, true, Default::default())},
        {"to": pool, "data": Bytes::from(Pool::globalStateCall {}.abi_encode())},
    ]);
    (
        "eth_simulateV1",
        json!([{"blockStateCalls": [{"calls": calls}], "validation": false}, tag]),
    )
}

/// Что делает: разбор ответа пробы. Принимает: блок запроса (селектор), ответ узла. Возвращает: комиссии. Ошибки
/// (текст): другой блок, откат, ответ не beforeSwap, не по ABI или комиссия вне uint16.
pub fn parse(tag: &Value, raw: &RawValue) -> Result<Fees, String> {
    let blocks: Vec<Block> =
        serde_json::from_str(raw.get()).map_err(|e| format!("ответ не разбирается: {e}"))?;
    let [block] = blocks.as_slice() else {
        return Err("ожидался один блок".into());
    };
    if tag["blockHash"]
        .as_str()
        .and_then(|h| h.parse::<B256>().ok())
        != Some(block.parent_hash)
    {
        return Err("симуляция на другом блоке".into());
    }
    let [fee, projected, before, after] = block.calls.as_slice() else {
        return Err("неполный ответ".into());
    };
    if [fee, projected, before, after]
        .iter()
        .any(|r| r.status != U64::from(1u8))
    {
        return Err("вызов откатился".into());
    }
    let abi = |e: GatewayError| e.message;
    let answer = call::decode::<IDirectPlugin::beforeSwapCall>(&before.return_data).map_err(abi)?;
    if answer.response.as_slice() != IDirectPlugin::beforeSwapCall::SELECTOR {
        return Err("ответ не селектор beforeSwap".into());
    }
    let base = match answer.overrideFee.to::<u32>() {
        0 => u32::from(
            call::decode::<Pool::globalStateCall>(&after.return_data)
                .map_err(abi)?
                .lastFee,
        ),
        fee => fee,
    };
    let swap =
        u16::try_from(base + answer.pluginFee.to::<u32>()).map_err(|_| "комиссия вне uint16")?;
    Ok(Fees {
        view: call::decode::<Pool::feeCall>(&fee.return_data).map_err(abi)?,
        projected: call::decode::<getCurrentFeeCall>(&projected.return_data).map_err(abi)?,
        swap,
    })
}

/// Что делает: пачка чтения пула с пробой последним запросом. Принимает: окружение, блок, прочие вызовы, пул, плагин.
/// Возвращает: ответы вызовов и комиссии. Ошибки: узел, форма ответа (parse).
pub(super) async fn read<const N: usize>(
    ctx: &Ctx,
    tag: &Value,
    views: [Request; N],
    (pool, plugin): (Address, Address),
) -> GatewayResult<([Bytes; N], Fees)> {
    let mut all = views.to_vec();
    all.push(request(ctx, tag, pool, plugin));
    let mut got = rpc::batch(ctx, &all).await?;
    let probe = got
        .pop()
        .ok_or_else(|| bad(ctx, "неполная пачка"))?
        .map_err(failed)?;
    let fees = parse(tag, &probe).map_err(|why| bad(ctx, &why))?;
    let mut out: Vec<Bytes> = Vec::with_capacity(N);
    for item in got {
        out.push(
            serde_json::from_str(item?.get())
                .map_err(|e| bad(ctx, &format!("ответ не байты: {e}")))?,
        );
    }
    let out = out.try_into().map_err(|_| bad(ctx, "неполная пачка"))?;
    Ok((out, fees))
}

#[cfg(test)]
#[path = "plugin_swap_fee_tests.rs"]
mod tests;
