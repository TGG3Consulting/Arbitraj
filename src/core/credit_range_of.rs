//! Файл: core/credit_range_of.rs
//! Что делает: решение 525 — диапазон прихода перевода (credit_range::bounds) по данным ядра при регистрации ожидания:
//! - net-budget (WithdrawalAmount::Wire): сумма запроса — debit, на провод по справочнику — wire (withdraw_amount.rs);
//! - Budget, отправитель — биржа со справочником сети: сумма запроса — qty, на провод — по справочнику (net-budget —
//!   wire; иначе qty − комиссия справочника, fee_for);
//! - отправитель DEX (справочника нет) и всё, что не посчиталось, — None: точка ± допуск, как раньше.
//!
//! Налог перевода — transfer_tax::pct (решение 495, что переводится), допуск — transfer.credit_amount_tolerance_pct
//! (получатель и монета); не задан — None.
//! Кто вызывает: credit_expect.rs (ticket_with_units).
//! От чего зависит: credit_range.rs, transfer_tax.rs, dirctx_venue.rs, withdraw_amount.rs, coin_key.rs, settings.
//! Настройки: transfer.credit_amount_tolerance_pct (читается).

use rust_decimal::Decimal;

use crate::core::types::{Asset, VenueId};
use crate::settings::read::At;

use super::credit_range::{Range, bounds};
use super::engine::Core;
use super::settlement_unit::UnitRatio;
use super::transfer_tax::Carry;

/// Диапазон по сумме запроса и сумме на проводе. Принимает: ядро, получатель, (монета, что переводится),
/// (сумма запроса, на провод по справочнику), единицы. Возвращает: диапазон или None (не посчитан). Ошибок нет.
pub(super) fn of(
    core: &Core,
    to: &VenueId,
    (asset, carry): (&Asset, Carry),
    (req, wire_ref): (Decimal, Decimal),
    ratio: &UnitRatio,
) -> Option<Range> {
    let coin = super::coin_key::scope_id(asset);
    let at = At {
        venue: Some(&to.0),
        coin: Some(&coin),
    };
    let tol = core
        .inner
        .deps
        .settings
        .decimal("transfer.credit_amount_tolerance_pct", at)
        .ok()?;
    let tax = super::transfer_tax::pct(core, to, asset, carry).ok()?;
    bounds(req, wire_ref, tax, ratio, tol).ok()
}

/// Диапазон Budget: только отправитель-биржа со справочником сети. Принимает: (откуда, куда), (монета, что
/// переводится), сеть, сумма запроса, единицы. Возвращает: как of. Ошибок нет.
pub(super) fn budget(
    core: &Core,
    (from, to): (&VenueId, &VenueId),
    (asset, carry): (&Asset, Carry),
    net: &str,
    qty: Decimal,
    ratio: &UnitRatio,
) -> Option<Range> {
    let info = super::dirctx_venue::network(core, from, asset, net)?;
    let wire = match super::withdraw_amount::for_network(qty, Some(&info)) {
        Ok(Some(a)) => a.wire,
        Ok(None) => qty - info.fee_for(qty)?,
        Err(_) => return None,
    };
    of(core, to, (asset, carry), (qty, wire), ratio)
}
