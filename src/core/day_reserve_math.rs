//! Файл: core/day_reserve_math.rs
//! Что делает: решение 573 (К1, К2, Я5, Л1, Л3) — арифметика резерва худшего убытка (вынесено из day_reserve.rs — размер
//! файла): потолок цены отмены по настройкам сети и худший убыток одной подписанной транзакции по значениям адаптера
//! (gateway/cycle_guard.rs SpendIn). Формула — шапка day_reserve.rs, п. 2.
//! Кто вызывает: core/day_reserve.rs, core/cycle_hooks.rs (cancel_cap, Bounds).
//! От чего зависит: gateway/cycle_guard.rs (SpendIn), settings, alloy-primitives (U256), rust_decimal.
//! Настройки: dex.gas_mode, send.exit_gas_cap_gwei, send.cancel_max_gas_gwei [площадка DEX].

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::gateway::cycle_guard::SpendIn;
use crate::settings::read::At;

use super::engine::Core;
/// Что делает: потолок цены отмены, wei (К2, см. шапку). Принимает: ядро, площадку. Ошибки: не задано ни одной.
pub fn cancel_cap(core: &Core, venue: &str) -> Result<U256, String> {
    let s = &core.inner.deps.settings;
    let at = At {
        venue: Some(venue),
        coin: None,
    };
    let legacy = s.text("dex.gas_mode", at).is_ok_and(|m| m == "legacy");
    let gwei = legacy
        .then(|| s.decimal("send.exit_gas_cap_gwei", at).ok())
        .flatten()
        .or_else(|| s.decimal("send.cancel_max_gas_gwei", at).ok())
        .ok_or(
            "нет границы худшего убытка: не задан потолок цены отмены (send.cancel_max_gas_gwei)",
        )?;
    wei(gwei * Decimal::from(1_000_000_000u64))
}

/// Десятичное wei → U256. Ошибки: отрицательное / не целое после округления вверх не помещается.
pub(super) fn wei(x: Decimal) -> Result<U256, String> {
    let n = x.ceil().to_string();
    U256::from_str_radix(&n, 10).map_err(|e| format!("сумма {x} wei не помещается: {e}"))
}

/// Ограничения пересчёта точной суммы, известные при W3.
#[derive(Clone)]
pub struct Bounds {
    /// Курс натива сети в USD-монете сети (котировка плана).
    pub native_usd: Decimal,
    /// Потолок цены отмены, wei (cancel_cap).
    pub cancel_cap: U256,
    /// Надбавка цены отмены, % (send.cancel_gas_bump_pct; не задана — 0).
    pub bump_pct: Decimal,
    /// Комиссия займа, USD-монета сети (0 — режим кошелька).
    pub fee_usd: Decimal,
}

/// Что делает: худший убыток одной транзакции, USD-монета сети (формула шапки п. 2). Принимает: значения адаптера,
/// ограничения. Ошибок нет.
pub fn worst(x: &SpendIn, b: &Bounds) -> Decimal {
    let tip = x.tip_cost.map_or(U256::ZERO, |(a, g)| {
        a.saturating_add(x.cap.saturating_mul(U256::from(g)))
    });
    let gas_cap = x.cap.saturating_mul(U256::from(x.gas));
    let by_need = x
        .base_need
        .saturating_sub(tip)
        .saturating_sub(x.value)
        .saturating_add(x.extra_payment);
    let gas = by_need.max(gas_cap);
    // Плата L1 исходной: base_need − (value + потолок × газ + tip) (0 у сетей без L1 и у бандла).
    let l1 = x
        .base_need
        .saturating_sub(x.value.saturating_add(gas_cap).saturating_add(tip));
    let bump = Decimal::ONE + b.bump_pct / Decimal::ONE_HUNDRED;
    let bumped = dec(x.cap)
        .checked_mul(bump)
        .and_then(|w| wei(w).ok())
        .unwrap_or(U256::MAX);
    let price = b.cancel_cap.max(bumped);
    let cancel = price.saturating_mul(U256::from(x.gas)).saturating_add(l1);
    let total = gas.max(cancel).saturating_add(tip);
    let native = dec(total).checked_div(Decimal::from(1_000_000_000_000_000_000u64));
    native
        .and_then(|n| n.checked_mul(b.native_usd))
        .unwrap_or(Decimal::MAX)
}

/// U256 → Decimal (насыщение на пределе Decimal — сумма заведомо больше любого лимита). Ошибок нет.
pub(super) fn dec(x: U256) -> Decimal {
    x.to_string().parse().unwrap_or(Decimal::MAX)
}
