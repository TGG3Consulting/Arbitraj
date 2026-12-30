//! Файл: core/gas_cash.rs
//! Что делает: решение 770 — к каким деньгам биржа торгует монету газа и сколько стоит их единица в валюте сети D: чаевые (tip_budget.rs) и цена прошлой оплаты
//! канала (channel_cost_rate.rs) берут книги всех валют биржи, а не только той, что совпала с D.
//! - Списка валют нет — одна пара, к основной валюте, и только если она и есть D: как раньше, без K;
//! - список есть — каждая валюта биржи, у которой есть K; валюта D — без умножения.
//!
//! Кто вызывает: tip_budget.rs, channel_cost_rate.rs. От чего зависит: quotes.rs (known), cash_unit.rs (K), balance_sell_check.rs (quote_of).
//! Настройки: venue.quote_asset, venue.quote_list — чтение.

use rust_decimal::Decimal;

use crate::core::types::{Cash, Unit, VenueId};
use crate::settings::venue_quotes;

use super::engine::Core;

/// Валюты пар монеты газа у биржи и множитель их цены в D. Принимает: ядро, биржу, валюту сети D, курсы (None — списков валют нет). Ошибок нет: K нет — валюты
/// в ответе нет.
pub(super) fn of(core: &Core, cex: &VenueId, d: &str, unit: Option<&Unit>) -> Vec<(Cash, Decimal)> {
    let Ok(main) = super::balance_sell_check::quote_of(core, cex) else { return vec![] };
    let listed = venue_quotes::is_set(&core.inner.deps.settings, &cex.0);
    let Some(unit) = unit.filter(|_| listed) else {
        return if main == d { vec![(Cash::Base, Decimal::ONE)] } else { vec![] };
    };
    let priced = |cur: String| {
        let k = unit.rates.ratio(cex, &cur).ok()?;
        Some((venue_quotes::label(&main, &cur), k.unwrap_or(Decimal::ONE)))
    };
    super::quotes::known(core, cex).into_iter().filter_map(priced).collect()
}
