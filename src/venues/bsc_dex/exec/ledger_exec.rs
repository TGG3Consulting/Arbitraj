//! Файл: venues/bsc_dex/exec/ledger_exec.rs
//! Что делает: решение 580 — исполнение пары RouterLedger шагом BASIN исполнителя через адаптер RouterLedgerAdapter
//! (contracts/RouterLedgerAdapter.sol): перевод в пару запрещён — вход принимает адаптер, обмен делает Router02 держателя
//! (`swapExactTokensForTokensSupportingFeeOnTransferTokens`), выплату — касса держателя. Адрес шага — dex.router (адаптер);
//! его код сверяется перед отправкой (exec/solidly_gate.rs fresh_cap → pools/ledger_state.rs fresh).
//! Н10 (судья 19.12, условие 1): откат шага Ledger (касса держателя меньше выплаты — гонка двух кошельков или чужой обмен
//! в другой паре держателя) — отдельной строкой журнала «dex.router_ledger» с причиной узла: видно частоту откатов.
//! Кто вызывает: exec/executor/entry.rs (params), exec/cycle_trade.rs (note — отказ цикла DEX↔DEX).
//! От чего зависит: pools/exec_kind.rs, exec/executor/kind.rs (Params), quote/route_calc.rs (Leg), ctx.rs (log).
//! Настройки: dex.router [DEX вида v2_router_ledger_v5].

use alloy_primitives::Address;

use crate::core::types::PoolState;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::pools::exec_kind::ExecKind;
use super::super::pools::family_variant::Variant;
use super::super::pools::registry::Entry;
use super::super::quote::route_calc::Leg;
use super::executor::kind::Params;

/// Признаки отката выплаты держателя в тексте узла: Router02 `_transferOut` / TransferHelper (UniswapV2Router02 SashimiSwap
/// L444, L451 — 'TransferHelper: TRANSFER_OUT_FAILED' / 'TRANSFER_FAILED') и погашение провайдера хранилища (Redeem…).
const MARKERS: [&str; 2] = ["TRANSFER_", "Redeem"];

/// Шаг исполнителя пары RouterLedger. Принимает: окружение, запись, вид шага, токен входа. Возвращает: None — не этот
/// вид (дальше общий путь entry.rs); иначе (Params::Basin, адаптер dex.router) или NoRoute (не тот вид шага/состояния,
/// токен не из пары).
pub fn params(ctx: &Ctx, e: &Entry, k: ExecKind, token_in: Address) -> Option<GatewayResult<(Params, Address)>> {
    if e.family.variant != Variant::RouterLedger {
        return None;
    }
    if k != ExecKind::Basin
        || !matches!(e.pool.state, PoolState::Ledger(_))
        || (token_in != e.pool.token0 && token_in != e.pool.token1)
    {
        return Some(Err(ctx.err(ErrorCode::NoRoute, "RouterLedger: не подтверждены форма и адрес шага V5")));
    }
    Some(ctx.dex_addr("dex.router", e.family.id).map(|a| (Params::Basin, a)))
}

/// Держатели ног Ledger цикла (для note; список берётся до передачи ног в исполнение). Ошибок нет.
pub fn holders(legs: &[Leg]) -> Vec<(&'static str, Address)> {
    legs.iter()
        .filter_map(|l| match &l.entry.pool.state {
            PoolState::Ledger(s) => Some((l.entry.family.id, s.holder)),
            _ => None,
        })
        .collect()
}

/// Н10: отказ цикла с ногой Ledger и признаком отката выплаты — отдельная строка журнала (Warn, «dex.router_ledger»).
/// Принимает: окружение, держатели ног (holders), ошибку цикла. Ошибок нет.
pub async fn note(ctx: &Ctx, held: &[(&'static str, Address)], e: &GatewayError) {
    let text = format!("{} {}", e.message, e.raw.as_deref().unwrap_or(""));
    if held.is_empty() || !MARKERS.iter().any(|m| text.contains(m)) {
        return;
    }
    let who: Vec<String> = held.iter().map(|(id, h)| format!("{id} {h:#x}")).collect();
    let msg = format!("RouterLedger: откат шага — касса держателя не заплатила ({}): {}", who.join(", "), e.message);
    ctx.log(Level::Warn, "dex.router_ledger", msg, None).await;
}
