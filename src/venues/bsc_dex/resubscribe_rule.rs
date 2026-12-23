//! Файл: venues/bsc_dex/resubscribe_rule.rs
//! Что делает: правило «пересобирать ли подписку DEX» на изменение настройки (rebuild_on) — вынесено из resubscribe.rs
//! (ориентир 200 строк; путь resubscribe::rebuild_on прежний — реэкспорт). При выносе ДОБАВЛЕНА ветка dex.router (решение
//! 270 п. 1, TASKS №184): смена самой dex.router пересобирает подписку, dex.router_mode, dex.router_runtime_hash,
//! dex.router_exact_tokens — нет, как и до выноса (раньше ни одна из них за подпиской не следила); остальное — дословно.
//! Кто вызывает: resubscribe.rs (watch), тесты. От чего зависит: ctx.rs. Настройки: dex.intermediate_dex_priced.

use super::ctx::Ctx;

/// Решение 276 (ревью): настройки, нужные только подписи промежуточной без биржи (pools/mid_dex.rs busy).
const LABEL_ONLY: [&str; 2] = ["venue.price_assets", "venue.quote_asset"];

/// Пересобирать ли подписку на изменение настройки name (имя уже прошло префиксы Watch). Принимает: окружение, имя.
/// Возвращает: false — имя из LABEL_ONLY (тем же сравнением по префиксу, что у Watch), а dex.intermediate_dex_priced
/// не «да» (нет, не задана или не читается), или имя начинается с dex.router, но это не сама dex.router; иначе true —
/// прежнее слежение (dex.intermediate_*, dex.native_ticker, dex.native_wrapped) не меняется. Ошибок нет.
pub fn rebuild_on(ctx: &Ctx, name: &str) -> bool {
    // Префикс «dex.router» в Watch — только сама dex.router (не dex.router_mode / _runtime_hash / _exact_tokens).
    if name.starts_with("dex.router") {
        return name == "dex.router";
    }
    !LABEL_ONLY.iter().any(|p| name.starts_with(p))
        || matches!(ctx.flag("dex.intermediate_dex_priced"), Ok(true))
}
