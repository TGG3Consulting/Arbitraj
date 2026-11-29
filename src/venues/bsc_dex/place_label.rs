//! Файл: venues/bsc_dex/place_label.rs
//! Что делает: подписи площадки DEX для текстов ошибок и журнала (аудит исполнения Base/Ethereum 28.11.2026, п. 7):
//! сеть — dex.chain площадки (у BSC прежнее «BSC»), расчётная монета — venue.quote_asset площадки (у BSC прежнее
//! «USDT»; у Base — USDC) вместо зашитых «BSC» и «USDT». Подписи поведения не меняют.
//! Один общий модуль подписей (слияние с labels.rs ветки claude/settle-quote-fix1 и pools/net_label.rs ветки
//! claude/settle-pools-fix1): ещё нативная монета (dex.native_ticker), «узел <сеть>» и «имя [площадка]».
//! Кто вызывает: exec/*, exec/executor/*, quote/*, pools/{pool_fail_note, stale_read, session, depth_facts, depth_log}.rs,
//! wallet/transfer.rs, frozen.rs.
//! От чего зависит: ctx.rs (настройки площадки).
//! Настройки: dex.chain, venue.quote_asset, dex.native_ticker [площадка DEX] — только чтение для подписи.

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

/// Что делает: подпись нативной монеты сети — dex.native_ticker (BNB у BSC, ETH у Base и Ethereum); не задана —
/// «(dex.native_ticker не задана)» (текст вида «нативная монета …» не удваивается). Принимает: окружение. Возвращает:
/// подпись. Ошибок нет.
pub fn native(ctx: &Ctx) -> String {
    match ctx.text("dex.native_ticker") {
        Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => "(dex.native_ticker не задана)".to_string(),
    }
}

/// Что делает: «узел <сеть>» для журнала. Принимает: окружение. Ошибок нет.
pub fn node(ctx: &Ctx) -> String {
    format!("узел {}", network(ctx))
}

/// Что делает: имя настройки с площадкой — «имя [площадка]». Принимает: окружение, имя. Ошибок нет.
pub fn setting(ctx: &Ctx, name: &str) -> String {
    format!("{name} [{}]", ctx.place.id)
}
