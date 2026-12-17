//! Файл: core/cycle_risk.rs
//! Что делает: решение 567 (Т3 — ответ Тиграна «дневной лимит убытка») — одно место выбора лимита потерь режима займа:
//! пара итога дня «DEX ↔ DEX» сети (dex_dex@сеть) в режиме займа — просадка (решение 414) не действует (слепка баланса
//! кошелька у займа нет: деньги цикла — займ), действует дневной лимит пары risk.max_daily_loss_usd (решение 258;
//! risk_ready его требует). Пара в режиме займа — заданы кредиторы dex_dex.lenders площадки сети, список кошельков
//! строки не пуст и у КАЖДОГО кошелька списка допущен свой заёмщик (cycle_wallets::borrower_ok): при смешанном списке
//! часть циклов идёт с кошелька — просадка остаётся (её слепок — сумма по списку, drawdown_fact.rs).
//! Кто вызывает: core/drawdown_cfg.rs (limit → active: risk_ready, risk.rs, daily_limit.rs, drawdown_*).
//! От чего зависит: day_pair.rs (kind_of, venue_or_dex), cycle_wallets.rs (borrower_ok), settings (dex_dex.lenders,
//! список кошельков строки — settings/accounts/edit_list.rs).
//! Настройки: dex_dex.lenders [площадка DEX сети] (только чтение).

use crate::core::types::VenueId;
use crate::settings::accounts::ROW_DEX_DEX;
use crate::settings::read::At;
use crate::settings::venue_dir::DirKind;

use super::engine::Core;

/// Что делает: пара — «DEX ↔ DEX» сети в режиме займа (см. шапку). Принимает: ядро, id пары итога дня. Возвращает: true —
/// дневной лимит вместо просадки. Ошибок нет: пара не циклов / площадки нет / не задано — false (как раньше).
pub fn flash_pair(core: &Core, p: &str) -> bool {
    if super::day_pair::kind_of(p) != Some(DirKind::DexDex) {
        return false;
    }
    let Some(v) = super::day_pair::venue_or_dex(core, p) else {
        return false;
    };
    let s = &core.inner.deps.settings;
    let at = At {
        venue: Some(&v),
        coin: None,
    };
    if !s.list("dex_dex.lenders", at).is_ok_and(|l| !l.is_empty()) {
        return false;
    }
    let list = s.accounts().list_at(ROW_DEX_DEX, &v);
    let venue = VenueId(v);
    !list.is_empty()
        && list
            .iter()
            .all(|w| super::cycle_wallets::borrower_ok(core, &venue, w))
}
