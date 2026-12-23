//! Файл: venues/bsc_dex/exec/ur_short.rs
//! Что делает: решение 248 (кейс SMARS 10.11: «проба сделки перед отправкой: шаг 0 откатился — код 3: execution
//! reverted: 0x849eaf98») — распознаёт откат Universal Router «мало на выходе» (минимум выхода обмена не набран) по
//! селектору custom error в данных отката или в тексте узла. Селекторы — keccak256 сигнатуры ошибки из официального
//! исходника (считает alloy sol!, проверка — tests/exit_ur_248.rs):
//! - V2TooLittleReceived() = 0x849eaf98 — PancakeSwap pancake-v4-universal-router 1b6d479e
//!   src/modules/pancakeswap/v2/V2SwapRouter.sol#L14 (объявление), #L75 (`if (amountOut < amountOutMinimum) revert
//!   V2TooLittleReceived();`); Uniswap universal-router edf19bfd contracts/modules/uniswap/v2/V2SwapRouter.sol#L13, #L94;
//! - V3TooLittleReceived() = 0x39d35496 — PancakeSwap src/modules/pancakeswap/v3/V3SwapRouter.sol#L26, #L115; Uniswap
//!   contracts/modules/uniswap/v3/V3SwapRouter.sol#L25, #L159;
//! - StableTooLittleReceived() = 0xcd7d97e4 — PancakeSwap src/modules/pancakeswap/StableSwapRouter.sol#L21, #L108;
//! - TooLittleReceived(uint256,uint256) = 0x4e86d23a — PancakeSwap infinity-periphery 56a7a4f5
//!   src/interfaces/IInfinityRouter.sol#L14 (откат — src/pool-cl/CLRouterBase.sol#L37, #L64, src/pool-bin/
//!   BinRouterBase.sol#L37, #L63, src/InfinityRouter.sol#L88);
//! - V4TooLittleReceived(uint256,uint256) = 0x8b063d73 — Uniswap v4-periphery 0c4e5bd3 src/interfaces/IV4Router.sol#L13
//!   (откат — src/V4Router.sol#L64, #L93, #L132);
//! - ExecutionFailed(uint256,bytes) = 0x2c4029e9 с сообщением BalanceTooLow() = 0xa3281672 — проверка баланса
//!   BALANCE_CHECK_ERC20 не набрала минимум: Dispatcher ставит success = false и BalanceTooLow (pancake-v4-universal-
//!   router src/base/Dispatcher.sol#L29, #L247-L259), execute откатывает ExecutionFailed (src/UniversalRouter.sol#L62-L63,
//!   src/interfaces/IUniversalRouter.sol#L6); Uniswap — contracts/base/Dispatcher.sol#L37, #L263-L274,
//!   contracts/UniversalRouter.sol#L84-L85.
//!
//! Свопы V2/V3 вызываются из dispatch напрямую (pancake-v4-universal-router src/base/Dispatcher.sol#L182, #L76) — их откат приходит как есть, без
//! обёртки ExecutionFailed (так и в журнале SMARS: «execution reverted: 0x849eaf98»).
//! Где селектор: CallResult.returnData (execution-apis 16caee27 src/schemas/execute.yaml CallResultFailure) или текст
//! узла «execution reverted: 0x…» (факт журнала бота; у eth_simulateV1 узла BSC returnData отката в журнале не записан);
//! решения 591 и 607 — и CallResult.error.data (check/revert_data.rs): reth на BSC, geth Ethereum, op-geth Base.
//! Кто вызывает: exec/ur_remeasure.rs; решение 591 (покупка с границей по порогу прибыли) — ещё exec/{trade_direct,
//! trade_smart, bundle_trade, bundle_send}.rs, exec/executor/trade.rs.
//! От чего зависит: alloy (sol!, SolError).
//! Настройки: нет.

use alloy::sol_types::SolError;
use alloy_primitives::hex;

use crate::core::types::{Side, TradeRequest};
use crate::gateway::buy_bound;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::check::{revert_data, simulate::CallResult};
use super::executor::{remeasure, remeasure_bare as bare};

alloy::sol! {
    /// Universal Router V2 (PancakeSwap и Uniswap): выход ниже amountOutMinimum.
    error V2TooLittleReceived();
    /// Universal Router V3: выход ниже amountOutMinimum.
    error V3TooLittleReceived();
    /// Universal Router PancakeSwap StableSwap: выход ниже amountOutMinimum.
    error StableTooLittleReceived();
    /// PancakeSwap Infinity (IInfinityRouter): выход ниже amountOutMinimum.
    error TooLittleReceived(uint256 minAmountOutReceived, uint256 amountReceived);
    /// Uniswap v4 (IV4Router): выход ниже amountOutMinimum.
    error V4TooLittleReceived(uint256 minAmountOutReceived, uint256 amountReceived);
    /// BALANCE_CHECK_ERC20: баланс получателя ниже минимума (сообщение ExecutionFailed).
    error BalanceTooLow();
    /// execute: команда без флага «можно откатиться» не прошла (IUniversalRouter).
    error ExecutionFailed(uint256 commandIndex, bytes message);
}

/// Ошибки «мало на выходе», которые приходят как есть: (селектор, имя для журнала).
pub const DIRECT: [([u8; 4], &str); 5] = [
    (V2TooLittleReceived::SELECTOR, "V2TooLittleReceived"),
    (V3TooLittleReceived::SELECTOR, "V3TooLittleReceived"),
    (StableTooLittleReceived::SELECTOR, "StableTooLittleReceived"),
    (TooLittleReceived::SELECTOR, "TooLittleReceived"),
    (V4TooLittleReceived::SELECTOR, "V4TooLittleReceived"),
];

/// Откат «мало на выходе» Universal Router: имя ошибки, если данные отката начинаются с её селектора или текст узла
/// содержит его hex; ExecutionFailed — только с сообщением BalanceTooLow (проверка баланса). Иные откаты (срок,
/// налог-контракт монеты, нет ликвидности) — None. Принимает: данные отката, текст узла. Ошибок нет.
pub fn too_little(data: &[u8], message: &str) -> Option<&'static str> {
    let text = message.to_ascii_lowercase();
    let has = |sel: &[u8; 4]| data.starts_with(sel) || text.contains(&hex::encode(sel));
    if let Some((_, name)) = DIRECT.iter().find(|(sel, _)| has(sel)) {
        return Some(name);
    }
    let low = BalanceTooLow::SELECTOR;
    let wrapped = ExecutionFailed::abi_decode(data).is_ok_and(|e| e.message.starts_with(&low));
    let in_text =
        text.contains(&hex::encode(ExecutionFailed::SELECTOR)) && text.contains(&hex::encode(low));
    (wrapped || in_text).then_some("ExecutionFailed(BalanceTooLow)")
}

/// Тексты «мало на выходе» обычных роутеров: UniswapV2Router02 и его копии (v2-periphery, require «…Router:
/// INSUFFICIENT_OUTPUT_AMOUNT»; без «Router:» — ошибка пары, не минимум), SwapRouter V3 (v3-periphery). Ответы узла —
/// tests/data/buy_bound_591/revert.json.
const ROUTERS: [&str; 2] = ["Router: INSUFFICIENT_OUTPUT_AMOUNT", "Too little received"];

/// «Мало на выходе» в данных отката или тексте — Universal Router или обычный роутер. Ошибок нет.
fn by_text(data: &[u8], text: &str) -> bool {
    too_little(data, text).is_some() || ROUTERS.iter().any(|w| text.contains(w))
}

/// Откат вызова по минимуму выхода: данные отката — из любого поля ответа (check/revert_data.rs: узел BSC кладёт
/// селектор в error.data, а returnData и текст пусты). Ошибок нет.
fn low(r: &CallResult) -> bool {
    named(r).is_some() || by_text(&[], text_of(r))
}

fn text_of(r: &CallResult) -> &str {
    r.error.as_ref().map_or("", |e| e.message.as_str())
}

/// Ошибка Universal Router «мало на выходе» по данным отката из любого поля ответа и тексту. Одна на покупку (591) и
/// продажу (607). Ошибок нет.
fn named(r: &CallResult) -> Option<&'static str> {
    too_little(&revert_data::of(r).unwrap_or_default(), text_of(r))
}

/// Решение 607: имя ошибки «мало на выходе», если проба ПРОДАЖИ ВЫХОДА откатилась по минимуму Universal Router, — по ней
/// exec/ur_remeasure.rs начинает пере-замер решения 248. Было: только returnData и текст; узлы Ethereum (geth), Base
/// (op-geth) и BSC на reth кладут селектор в error.data — пере-замер не начинался. Прежний разбор — первым. Принимает:
/// запрос, итоги пробы. None — покупка, продажа входа, проба прошла или откат другой. Ошибок нет.
pub fn exit_short(req: &TradeRequest, res: &[CallResult]) -> Option<&'static str> {
    if req.side != Side::Sell || !req.exit_position {
        return None;
    }
    let r = res.iter().find(|r| !r.ok())?;
    too_little(&r.return_data, text_of(r)).or_else(|| named(r))
}

/// Решение 591 (В10): проба покупки с границей по порогу прибыли откатилась «мало на выходе» — «цена ушла» (пересчёт
/// 381), а не пауза. Принимает: запрос, итоги пробы, её разбор. Возвращает: пробу прошла (None — пере-замера нет). Без
/// признака и у продажи ошибка прежняя.
pub fn judged(
    req: &TradeRequest,
    res: &[CallResult],
    out: GatewayResult<()>,
) -> GatewayResult<Option<GatewayError>> {
    out.map(|()| None)
        .map_err(|e| match res.iter().find(|r| !r.ok()) {
            Some(r) if low(r) => buy_bound::moved(req, e),
            _ => e,
        })
}

/// Решение 591 (критика реализации, М3): у бандла покупки с признаком — данные отката симуляции в ошибку (в тексте их
/// может не быть), чтобы unsent узнал минимум. Без признака ошибка прежняя.
pub fn with_data(res: &[CallResult], e: GatewayError) -> GatewayError {
    let first = res.iter().find(|r| !r.ok()).and_then(revert_data::of);
    match first {
        Some(d) if buy_bound::marked() => e.with_raw(hex::encode_prefixed(d)),
        _ => e,
    }
}

/// Решение 591 (критика реализации, В1): отказ покупки с признаком ДО подписи — симуляция бандла или оценка газа
/// (eth_estimateGas, exec/txs.rs) откатилась по минимуму выхода → «цена ушла». Только без транзакции и без «чем найти»;
/// отказ каналов (ChannelRejected) сюда не входит: подписанная транзакция уже уходила. Пустой откат оценки газа у v5/v6 —
/// тоже минимум: проба на том же вызове только что прошла. Принимает: запрос, ошибку. Ошибок нет.
pub fn unsent(req: &TradeRequest, e: GatewayError) -> GatewayError {
    let early = matches!(e.code, ErrorCode::SwapReverted | ErrorCode::NoRoute);
    if !early || e.tx.is_some() || e.pending.is_some() {
        return e;
    }
    let raw = e.raw.as_deref().unwrap_or_default();
    // Ответ узла целиком (node/jsonrpc.rs) — тот же вид ошибки, что у вызова eth_simulateV1.
    let answer = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|v| serde_json::from_value(v.get("error")?.clone()).ok())
        .map(|error| CallResult {
            status: Default::default(),
            return_data: Default::default(),
            gas_used: Default::default(),
            error: Some(error),
            logs: Vec::new(),
        });
    let by_answer =
        answer.is_some_and(|r| low(&r) || remeasure::is_min_out(&r) || bare::is_bare_revert(&r));
    if by_answer || by_text(&[], &format!("{} {raw}", e.message)) {
        return buy_bound::moved(req, e);
    }
    e
}
