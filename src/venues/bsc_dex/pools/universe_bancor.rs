//! Файл: venues/bsc_dex/pools/universe_bancor.rs
//! Что делает: решение 620 (К27) — предотбор вселенной у видов без баланса на адресе пула, чьи пары берёт не всякий круг:
//! - Bancor 2.1, один конвертер — резервы самого конвертера (getConnectorBalance; монета резерва может быть нативной, тогда вместо
//!   обёртки спрашивается она). Дальше — общий порог и сон; будит LiquidityAdded конвертера (universe_wake_topics.rs);
//! - Bancor 2.1 через мост (два конвертера, ключ «a/b») — не берётся: у исполнителя такого шага нет
//!   (exec/executor/entry.rs fits_ok). Без закреплённого модуля шага не берётся и одиночный;
//! - Rubicon — не берётся: шага исполнителя у него нет, круг неисполним (pools/exec_kind.rs).
//!
//! Рынок CEX ↔ DEX эти пулы ведёт как раньше: вселенная — только для кругов.
//! Кто вызывает: pools/universe_state.rs.
//! От чего зависит: pools/{bancor_legacy, universe_enum, universe_store}.rs, exec/executor/entry_module.rs (pinned).
//! Настройки: dex.native_wrapped; dex.router, dex.module_runtime_hashes [Bancor 2.1] — через entry_module.
//!
//! getConnectorBalance (откат ERR_INVALID_RESERVE на чужую монету) и LiquidityAdded — StandardPoolConverter.sol,
//! https://github.com/bancorprotocol/contracts-solidity/tree/78c5736da250f396616e31e96087cb28e2a5dbbe .

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use super::super::ctx::Ctx;
use super::super::exec::bancor_legacy_wallet::NATIVE;
use super::super::exec::executor::entry_module;
use super::bancor_legacy::ILegacy;
use super::families::{self, Family};
use super::family_variant::Variant;
use super::universe_enum::Answer;
use super::universe_state::Kind;
use super::universe_store::UniPool;

/// Вид, который во вселенную не идёт (см. шапку); `keyed` — у пула ключ пары вместо адреса. Ошибок нет.
fn unusable(v: Variant, keyed: bool) -> bool {
    v == Variant::RubiconClassic || (v == Variant::BancorLegacy && keyed)
}

/// Оценка пула с ключом пары справочника: без предотбора. Ошибок нет.
pub fn keyed(ctx: &Ctx, p: &UniPool) -> Kind {
    match families::classify(ctx, &p.family) {
        Ok(f) if unusable(f.variant, true) => Kind::Skip,
        _ => Kind::Direct,
    }
}

/// Оценка пула со своим адресом, кроме менеджеров и хранилищ. Ошибок нет.
pub fn own(ctx: &Ctx, f: &Family) -> Kind {
    match f.variant {
        v if unusable(v, false) => Kind::Skip,
        Variant::BancorLegacy => match (entry_module::pinned(ctx, f.id), ctx.addr("dex.native_wrapped")) {
            (Some(_), Ok(wrapped)) => Kind::Bancor { wrapped },
            _ => Kind::Skip,
        },
        v if v.screen_direct() => Kind::Direct,
        _ => Kind::Erc20,
    }
}

/// Вопросы конвертеру: резерв каждой монеты пары, а с обёрткой — и нативной. Ошибок нет.
pub fn calls(p: &UniPool, wrapped: Address) -> Vec<(Address, Bytes)> {
    let native = [p.token0, p.token1].contains(&wrapped).then_some(NATIVE);
    [p.token0, p.token1]
        .into_iter()
        .chain(native)
        .map(|asset| (p.address, Bytes::from(ILegacy::getConnectorBalanceCall { asset }.abi_encode())))
        .collect()
}

/// Резервы (token0, token1) по ответам calls. None — у конвертера нет одной из монет или резерв пуст. Ошибок нет.
pub fn amounts(p: &UniPool, wrapped: Address, a: &[Answer]) -> Option<(U256, U256)> {
    let at = |i: usize| {
        let b = a.get(i)?.as_ref().ok()?;
        ILegacy::getConnectorBalanceCall::abi_decode_returns(b).ok().filter(|v| !v.is_zero())
    };
    let side = |i: usize, t: Address| at(i).or_else(|| if t == wrapped { at(2) } else { None });
    side(0, p.token0).zip(side(1, p.token1))
}

#[cfg(test)]
#[path = "universe_bancor_tests.rs"]
mod tests;
