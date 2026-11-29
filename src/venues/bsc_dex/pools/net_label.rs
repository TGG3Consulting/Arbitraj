//! Файл: venues/bsc_dex/pools/net_label.rs
//! Что делает: подписи журнала и экранов пулов по площадке DEX, а не зашитые «BSC» / «USDT» (аудит f9c83908, п. 11):
//! сеть — dex.chain площадки (bsc, base, ethereum …), валюта котировок — venue.quote_asset площадки.
//! Кто вызывает: pools/{pool_fail_note, stale_read, session, depth_facts, depth_log}.rs.
//! От чего зависит: ctx.rs.
//! Настройки: dex.chain, venue.quote_asset [площадка DEX] (только чтение).

use super::super::ctx::Ctx;

/// Что делает: сеть площадки для подписи. Принимает: окружение. Возвращает: dex.chain; не задана — «площадки <id>».
/// Ошибок нет.
pub fn chain(ctx: &Ctx) -> String {
    match ctx.text("dex.chain") {
        Ok(c) if !c.trim().is_empty() => c.trim().to_string(),
        _ => format!("площадки {}", ctx.place.id),
    }
}

/// Что делает: «узел <сеть>» для журнала. Принимает: окружение. Ошибок нет.
pub fn node(ctx: &Ctx) -> String {
    format!("узел {}", chain(ctx))
}

/// Что делает: тикер валюты котировок площадки (venue.quote_asset). Принимает: окружение. Возвращает: тикер; не задан —
/// «валюта котировок». Ошибок нет.
pub fn quote(ctx: &Ctx) -> String {
    match ctx.text("venue.quote_asset") {
        Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => "валюта котировок".to_string(),
    }
}

/// Что делает: имя настройки с площадкой — «имя [площадка]». Принимает: окружение, имя. Ошибок нет.
pub fn setting(ctx: &Ctx, name: &str) -> String {
    format!("{name} [{}]", ctx.place.id)
}
