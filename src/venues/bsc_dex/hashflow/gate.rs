//! Допуск отправки подписанной RFQ по источнику (Н9: вынесено из hashflow/dispatch.rs): какой источник отправляет, его
//! предел газа и действует ли ещё котировка (включён, то же поколение настроек, срок).
//! Кто вызывает: hashflow/dispatch.rs (marker, reserve, native_send), hashflow/execute.rs (Gate::Hashflow).
//! От чего зависит: enabled / timely источников, exec/swap_ctx.rs.
//! Настройки: *.gas_budget_native, hashflow.source, hashflow.min_validity_ms и *.trading источников.
use crate::venues::bsc_dex::{
    airswap, ctx::Ctx, dexalot, epsilon, exec::swap_ctx::SwapCtx, gladius,
    hashflow::{self, routing},
    native_rfq, raindex, rfq_api::{self, Kind}, textile, tokenlon, zeroex,
};

pub(in crate::venues::bsc_dex::hashflow) enum Gate {
    Hashflow(String),
    Native { generation: u64, mixed: bool },
    Textile(u64),
    ZeroEx(u64),
    Dexalot(u64),
    Swaap(u64),
    Renegade(u64),
    AirSwap(u64),
    Tokenlon(u64),
    Gladius(u64),
    Raindex { generation: u64, mixed: bool },
    Epsilon { generation: u64, mixed: bool },
}
impl Gate {
    /// Что делает: допуск по доказательству записи. Принимает: контекст разбора, поколение настроек, денежный ли шаг.
    pub(super) fn of(c: &SwapCtx, generation: u64, mixed: bool) -> Self {
        if c.zeroex.is_some() {
            Self::ZeroEx(generation)
        } else if c.dexalot.is_some() {
            Self::Dexalot(generation)
        } else if c.tokenlon.is_some() {
            Self::Tokenlon(generation)
        } else if c.airswap.is_some() {
            Self::AirSwap(generation)
        } else if c.textile.is_some() {
            Self::Textile(generation)
        } else if c.epsilon.is_some() {
            Self::Epsilon { generation, mixed }
        } else if c.raindex.is_some() {
            Self::Raindex { generation, mixed }
        } else if c.gladius.is_some() {
            Self::Gladius(generation)
        } else if c.swaap.is_some() {
            Self::Swaap(generation)
        } else if c.renegade.is_some() {
            Self::Renegade(generation)
        } else {
            Self::Native { generation, mixed }
        }
    }
    /// Что делает: настройка предела газа источника.
    pub(super) fn budget(&self) -> &'static str {
        match self {
            Self::Hashflow(_) => "hashflow.gas_budget_native",
            Self::Dexalot(_) => "dexalot.gas_budget_native",
            Self::Swaap(_) => Kind::Swaap.keys().gas_budget_native,
            Self::Renegade(_) => Kind::Renegade.keys().gas_budget_native,
            Self::Tokenlon(_) => "tokenlon.gas_budget_native",
            Self::AirSwap(_) => "airswap.gas_budget_native",
            Self::ZeroEx(_) => "zeroex.gas_budget_native",
            Self::Textile(_) => "textile.gas_budget_native",
            Self::Native { .. } => "native_rfq.gas_budget_native",
            Self::Epsilon { .. } => "epsilon.gas_budget_native",
            Self::Raindex { .. } => "raindex.gas_budget_native",
            Self::Gladius(_) => "gladius.gas_budget_native",
        }
    }
    /// Что делает: котировка ещё допущена к отправке. Принимает: контекст, срок котировки в секундах.
    pub(super) fn active(&self, ctx: &Ctx, expiry: u64) -> bool {
        let same = |g: &u64| ctx.settings.generation() == *g;
        match self {
            Self::Hashflow(source) => {
                hashflow::enabled(ctx)
                    && ctx.text("hashflow.source").ok().as_ref() == Some(source)
                    && ctx
                        .int("hashflow.min_validity_ms")
                        .is_ok_and(|m| routing::expiry_ok(expiry, m))
            }
            Self::Epsilon { generation, .. } => {
                epsilon::enabled(ctx) && same(generation) && raindex::timely(expiry)
            }
            Self::Raindex { generation, .. } => {
                raindex::enabled(ctx) && same(generation) && raindex::timely(expiry)
            }
            Self::Gladius(g) => gladius::enabled(ctx) && same(g) && gladius::timely(ctx, expiry),
            Self::Dexalot(g) => dexalot::enabled(ctx) && same(g) && dexalot::timely(ctx, expiry),
            Self::Swaap(g) => signed(ctx, Kind::Swaap, expiry) && same(g),
            Self::Renegade(g) => signed(ctx, Kind::Renegade, expiry) && same(g),
            Self::Tokenlon(g) => tokenlon::enabled(ctx) && same(g) && tokenlon::timely(ctx, expiry),
            Self::AirSwap(g) => airswap::enabled(ctx) && same(g) && airswap::timely(ctx, expiry),
            Self::ZeroEx(g) => zeroex::enabled(ctx) && same(g) && zeroex::current(expiry),
            Self::Textile(g) => textile::enabled(ctx) && same(g) && textile::current(expiry),
            Self::Native { generation, .. } => {
                native_rfq::enabled(ctx)
                    && same(generation)
                    && native_rfq::routing::timely(ctx, expiry)
            }
        }
    }
}

fn signed(ctx: &Ctx, k: Kind, expiry: u64) -> bool {
    rfq_api::enabled(ctx, k) && rfq_api::timely(ctx, k, expiry)
}
