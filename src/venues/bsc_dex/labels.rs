//! Файл: venues/bsc_dex/labels.rs
//! Что делает: аудит котировки Base и Ethereum 28.11.2026 — подписи сети, расчётной и нативной монеты для текстов
//! причин и ошибок адаптера DEX вместо зашитых «BSC», «USDT», «BNB»: значения из настроек площадки, не заданы — имя
//! незаданной настройки. Подпись не меняет поведения: расчёт и исполнение читают сами настройки, а не подписи. Подпись монеты газа —
//! gas_ticker.rs label.
//! Кто вызывает: quote/{breaks, fills, cycle_legs, brokerbot_depth, depth_band, smart, direct_route, graph_route,
//! graph_exec, select}.rs, exec/{cycle_gate, cycle_steps, cycle_dry, dry_swap, dry_size, bundle_send}.rs.
//! От чего зависит: ctx.rs (чтение настроек).
//! Настройки: dex.chain, venue.quote_asset, dex.native_ticker [площадка DEX] — только читаются.

use super::ctx::Ctx;

/// Что делает: подпись сети площадки — dex.chain (bsc, base, ethereum); не задана — id площадки (как wallet/transfer.rs).
/// Принимает: окружение. Возвращает: подпись. Ошибок нет.
pub fn net(ctx: &Ctx) -> String {
    ctx.text("dex.chain")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| ctx.place.id.to_string())
}

/// Что делает: подпись расчётной монеты — venue.quote_asset площадки (USDT на BSC); не задана — «(venue.quote_asset не
/// задана)» (текст вида «нативная монета …» не удваивается).
/// Принимает: окружение. Возвращает: подпись. Ошибок нет.
pub fn quote(ctx: &Ctx) -> String {
    ctx.text("venue.quote_asset")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "(venue.quote_asset не задана)".to_string())
}

/// Что делает: подпись нативной монеты сети — dex.native_ticker (BNB на BSC, ETH на Base и Ethereum); не задана —
/// «(dex.native_ticker не задана)». Принимает: окружение. Возвращает: подпись. Ошибок нет.
pub fn native(ctx: &Ctx) -> String {
    ctx.text("dex.native_ticker")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "(dex.native_ticker не задана)".to_string())
}
