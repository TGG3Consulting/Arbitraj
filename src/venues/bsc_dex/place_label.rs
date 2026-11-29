//! Файл: venues/bsc_dex/place_label.rs
//! Что делает: подписи площадки DEX для текстов ошибок и журнала (аудит исполнения Base/Ethereum 28.11.2026, п. 7):
//! сеть — dex.chain площадки (у BSC прежнее «BSC»), расчётная монета — venue.quote_asset площадки (у BSC прежнее
//! «USDT»; у Base — USDC) вместо зашитых «BSC» и «USDT». Подписи поведения не меняют.
//! Кто вызывает: exec/{trade,presell,ur_remeasure}.rs, exec/executor/remeasure.rs, wallet/transfer.rs.
//! От чего зависит: ctx.rs (настройки площадки).
//! Настройки: dex.chain, venue.quote_asset [площадка DEX] — только чтение для подписи.

use super::ctx::Ctx;

/// Что делает: подпись сети площадки — dex.chain заглавными (bsc → BSC, base → BASE); не задана — «сети площадки».
/// Принимает: окружение. Возвращает: подпись. Ошибок нет.
pub fn network(ctx: &Ctx) -> String {
    match ctx.text("dex.chain") {
        Ok(c) if !c.trim().is_empty() => c.trim().to_uppercase(),
        _ => "сети площадки".to_string(),
    }
}

/// Что делает: подпись расчётной монеты площадки — venue.quote_asset (USDT у BSC, USDC у Base); не задана —
/// «расчётной монеты». Принимает: окружение. Возвращает: подпись. Ошибок нет.
pub fn quote(ctx: &Ctx) -> String {
    match ctx.text("venue.quote_asset") {
        Ok(q) if !q.trim().is_empty() => q.trim().to_string(),
        _ => "расчётной монеты".to_string(),
    }
}
