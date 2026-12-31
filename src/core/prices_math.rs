//! Файл: core/prices_math.rs
//! Что делает: счёт цен сигнала (вынесено из prices.rs решением 622 без изменений): общая глубина сторон в единицах
//! каждой, цены за единицу стороны покупки, комиссии котировки в USDT.
//! Кто вызывает: core/prices.rs.
//! От чего зависит: settlement_unit.rs (UnitRatio), signal_types.rs (Prices), no_price.rs, deps.rs (настройки).
//! Настройки: venue.quote_asset (по площадке).

use rust_decimal::Decimal;

use crate::core::types::{CostKind, Quote, Side, Unit};
use crate::settings::read::At;

use super::deps::Deps;
use super::no_price::{NoPriceReason, OwnKind};
use super::settlement_unit::UnitRatio;
use super::signal::Prices;

/// Сравнивает нативные глубины. Если B уже покрывает A, не округляем объём дважды при A → B → A.
pub(super) fn common_depth(a: Decimal, b: Decimal, units: UnitRatio) -> Result<Decimal, String> {
    if b >= units.to_sell(a)? {
        Ok(a)
    } else {
        Ok(a.min(units.to_buy(b)?))
    }
}

/// Цена за единицу A для сравнения. Исходную котировку B сохраняем для её стакана и ряда σ.
pub(super) fn quoted_prices(
    qa: &Quote,
    qb: &Quote,
    qty: Decimal,
    fees: Decimal,
    units: UnitRatio,
) -> Result<Prices, NoPriceReason> {
    let notional = qa.avg_price * qty;
    Ok(Prices {
        buy: qa.avg_price,
        sell: units.to_sell(qb.avg_price)?,
        venue_sale: (!units.is_identity()).then_some(super::signal_types::VenueSale {
            price: qb.avg_price,
            qty: qb.fillable_qty,
        }),
        fees_pct: if notional.is_zero() {
            Decimal::ZERO
        } else {
            fees / notional * Decimal::ONE_HUNDRED
        },
        qty,
        buy_at: qa.at,
        sell_at: qb.at,
        own: (qa.raw.is_some() || qb.raw.is_some()).then(|| (qa.own_price().get(), qb.own_price().get())),
    })
}

pub(super) fn protocol_payments(q: &Quote) -> impl Iterator<Item = &crate::core::types::Cost> {
    q.costs
        .iter()
        .filter(|c| c.kind == CostKind::ProtocolFee && !c.in_price)
}

/// Процентные комиссии котировки, которых нет в цене (торговая комиссия, комиссия пула), в USDT.
/// Комиссия в монете переводится по средней цене котировки.
/// Ошибки: не задана котируемая монета площадки; комиссия в другой валюте (её переводит convert.rs).
/// Решение 510: валюта комиссии не пересчитывается — вид FeeCurrency со стороной и площадкой котировки.
/// Решение 770: котировка уже в валюте сети расчёта `unit`; None — валюта одна, основная валюта площадки.
pub(super) fn fee_usdt(deps: &Deps, q: &Quote, side: Side, unit: Option<&Unit>) -> Result<Decimal, NoPriceReason> {
    let quote_ticker = match unit {
        Some(u) => u.d().to_string(),
        None => crate::settings::venue_quotes::base(&deps.settings, At { venue: Some(&q.venue.0), coin: None })
            .map_err(|e| e.message)?,
    };
    let mut sum = Decimal::ZERO;
    for c in q
        .costs
        .iter()
        .filter(|c| !c.in_price && matches!(c.kind, CostKind::TradeFee | CostKind::PoolFee))
    {
        sum += if c.asset == quote_ticker {
            c.amount
        } else if c.asset == q.asset.ticker {
            c.amount * q.avg_price
        } else {
            return Err(NoPriceReason::own(
                OwnKind::FeeCurrency,
                Some(side),
                Some(&q.venue),
                format!(
                    "{}: комиссия в {} — в грубом спреде не пересчитывается",
                    q.venue.0, c.asset
                ),
            ));
        };
    }
    Ok(sum)
}
