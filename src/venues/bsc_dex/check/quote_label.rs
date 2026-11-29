//! Файл: venues/bsc_dex/check/quote_label.rs
//! Что делает: тикер расчётной монеты площадки (venue.quote_asset) для подписей проверок — сумм сверки и пробы, причин
//! «не переводится в единицы»: у BSC — USDT, как раньше, у Base — USDC (раньше во всех текстах было «USDT»).
//! Кто вызывает: check/{quoter_amount, quoter_verify, hooks_probe, pass_probe, service_tax}.rs.
//! От чего зависит: ctx.rs.
//! Настройки: venue.quote_asset [площадка DEX].

use super::super::ctx::Ctx;

/// Что делает: тикер venue.quote_asset площадки для текста.
/// Принимает: окружение площадки.
/// Возвращает: тикер; не задан — «(venue.quote_asset не задана)» (как алерт паузы пула ветки claude/settle-node-fix1),
/// сама проверка такую причину пишет там, где настройку читает.
/// Ошибки: нет.
pub fn of(ctx: &Ctx) -> String {
    ctx.text("venue.quote_asset")
        .unwrap_or_else(|_| "(venue.quote_asset не задана)".into())
}
