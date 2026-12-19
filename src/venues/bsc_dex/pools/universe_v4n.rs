//! Файл: venues/bsc_dex/pools/universe_v4n.rs
//! Что делает: решение 579, этап 3 («все монеты и все пары», суд: пары с нативной валютой сети) — пул обычного Uniswap
//! V4 вселенной с нативной валютой (currency0 = адрес 0, v4-core Currency.sol ADDRESS_ZERO; ETH в Ethereum/Base, BNB в
//! BSC) больше не отбрасывается предотбором (universe_state.rs Skip по адресу 0): до предотбора пара пула получает
//! обёртку dex.native_wrapped на месте currency0 — то же правило, что у рынка (v4_native.rs substitute: порядок ключа,
//! ключ и PoolId не меняются). Дальше пул идёт как любой: оценка StateView по PoolId (universe_state.rs Cl), курс и граф
//! — по обёртке (WETH / WBNB — ликвидная монета, quote/bases_liquid.rs), подключение — verify_v4.rs (ключ у менеджера,
//! та же подстановка, пара сверяется как множество). Исполнимость нативного пула — не здесь (решение 584; сейчас
//! exec/solidly_gate.rs и swap_v4.rs отказывают по v4_native.rs refusal).
//! Без обёртки, пара «нативная / обёртка», launch_* / deli_* (своё правило валют) — пул как был (Skip, как раньше).
//! Кто вызывает: pools/universe_screen.rs (screen — до оценки). Тесты — tests/nocex_579_v4_native.rs (запись Initialize).
//! От чего зависит: pools/{v4_native, families, universe_store}.rs, ctx.rs.
//! Настройки: dex.native_wrapped [площадка DEX]; вид пула — dex.kind DEX.

use alloy_primitives::Address;

use super::super::ctx::Ctx;
use super::families::{self, Family};
use super::universe_store::UniPool;
use super::v4_native;

/// Что делает: пара пула с обёрткой вместо нативной (см. шапку) — чистая функция. Принимает: вид, обёртку (None — не
/// задана), пул. Возвращает: пул (без нативной или правило не применимо — как был). Ошибок нет.
pub fn pair(f: &Family, wrapped: Option<Address>, mut p: UniPool) -> UniPool {
    if !p.token0.is_zero() || !v4_native::applies(f) {
        return p;
    }
    if let Some(w) = wrapped.filter(|w| !w.is_zero() && *w != p.token1) {
        p.token0 = w;
    }
    p
}

/// Что делает: то же по настройкам площадки (вид — families::classify, обёртка — dex.native_wrapped). Ошибок нет: вид не
/// подключён — пул как был.
pub fn native(ctx: &Ctx, p: UniPool) -> UniPool {
    if !p.token0.is_zero() {
        return p;
    }
    match families::classify(ctx, &p.family) {
        Ok(f) => pair(f, ctx.addr("dex.native_wrapped").ok(), p),
        Err(_) => p,
    }
}
