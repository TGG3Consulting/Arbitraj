//! Файл: core/gas_cash.rs
//! Что делает: решение 770 — к каким деньгам биржа торгует монету газа и сколько стоит их единица в валюте сети D: чаевые (tip_budget.rs) и цена прошлой оплаты
//! канала (channel_cost_rate.rs) берут книги всех валют биржи (books), а не только той, что совпала с D; cost — цена количества газа по такой книге.
//! - Списка валют нет — одна пара, к основной валюте, и только если она и есть D: как раньше, без K;
//! - список есть — каждая валюта биржи, у которой есть K; валюта D — без умножения.
//!
//! Кто вызывает: tip_budget.rs, channel_cost_rate.rs. От чего зависит: quotes.rs (known), cash_unit.rs (K), balance_sell_check.rs (quote_of).
//! Настройки: venue.quote_asset, venue.quote_list, venue.book_stale_ms — чтение.

use rust_decimal::Decimal;

use crate::core::types::{Cash, Side, Unit, VenueId};
use crate::gateway::tip_budget::ProfitBudget;
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::engine::Core;

/// Валюты пар монеты газа у биржи и множитель их цены в D. Принимает: ядро, биржу, валюту сети D, курсы (None — списков валют нет). Ошибок нет: K нет — валюты
/// в ответе нет.
fn pairs(core: &Core, cex: &VenueId, d: &str, unit: Option<&Unit>) -> Vec<(Cash, Decimal)> {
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

/// Книги монеты газа: биржа, валюта пары, множитель цены в валюту сети `d`; порядок бирж прежний. Ошибок нет.
pub(super) fn books(core: &Core, d: &str) -> Vec<(VenueId, Cash, Decimal)> {
    let unit = super::cash_rate::unit(core, d, false);
    let of = |cex: VenueId| pairs(core, &cex, d, unit.as_ref()).into_iter().map(move |(pair, k)| (cex.clone(), pair, k));
    core.cex_ids().into_iter().flat_map(of).collect()
}

/// Что делает: сколько валюты сети стоит единица монеты газа `gas`, если купить её `amount` по первой свежей книге, где она есть целиком. Запросов к биржам нет.
/// Принимает: ядро, монету газа, валюту сети, количество. None — такой книги нет. Ошибок нет.
pub fn price(core: &Core, gas: &str, d: &str, amount: Decimal) -> Option<Decimal> {
    for (cex, pair, k) in books(core, d) {
        let Ok(ms) = core.inner.deps.settings.integer("venue.book_stale_ms", At { venue: Some(&cex.0), coin: None }) else {
            continue;
        };
        let market = crate::market_rd!(core.inner.market);
        let Some(book) = super::ask::own_book(&market, &cex, gas, &pair) else {
            continue;
        };
        if ProfitBudget::deadline(book.at(), ms).is_none() {
            continue;
        }
        let (mut left, mut total) = (amount, Decimal::ZERO);
        for ask in book.rows(Side::Buy) {
            if ask.price <= Decimal::ZERO || ask.qty <= Decimal::ZERO {
                break;
            }
            let qty = left.min(ask.qty);
            total = total.checked_add(qty.checked_mul(ask.price)?)?;
            left -= qty;
            if left.is_zero() {
                return total.checked_mul(k)?.checked_div(amount);
            }
        }
    }
    None
}
