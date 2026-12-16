//! Файл: core/ticker_unit_check.rs
//! Что делает: решение 561 — «отказ по противоречию». После расчёта цен сигнала направления (prices.rs compare) цены
//! сторон за одну и ту же единицу сравниваются: отношение r = sell / buy дальше от 1, чем √10 (ближайшая степень десяти
//! отношения ≠ 0 — это округление до степени десяти, не настройка и не порог прибыли), а у одной из сторон единица
//! тикера не подтверждена (ticker_unit.rs: Unconfirmed) или задана владельцем числом ≠ 1 (Owner — защита от ошибки
//! ввода 100 вместо 1000; «=1» — подтверждение владельца, не проверяется: правка критика П2) — цены нет, вид
//! OwnKind::UnitUnconfirmed, причина на «Живом экране» и в сводке «нет цены». Цены согласованы (k = 0) — Prices те же
//! байт в байт; у подтверждённых сторон (Api, Plain, DEX) проверки нет — сверхспреды как раньше.
//! Первый отказ направления — одна запись журнала core.unit (повтор — без записи, до согласования цен); первый отказ
//! по паре монета + биржа за запуск — уведомление coin.ticker_unit (изменение владельца В3) с отношением ~10^k и
//! подсказкой строки для venue.ticker_units (подсказка — по ценам, решение — за владельцем).
//! Кто вызывает: core/prices.rs (compare — оболочка над расчётом цен; все пути цены сигнала проходят через неё).
//! От чего зависит: ticker_unit.rs (basis), no_price.rs, signal_types.rs (Prices), deps (журнал, уведомления).
//! Настройки: нет (venue.ticker_units — через ticker_unit.rs).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Side, VenueId};
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd, wr};
use super::no_price::{NoPriceReason, OwnKind};
use super::signal_types::Prices;
use super::ticker_unit::Basis;

/// Код события уведомлений (notify/catalog.rs).
pub const EVENT: &str = "coin.ticker_unit";

/// Что делает: ближайшая степень десяти отношения r (> 0) без логарифмов: k = 0, пока r² < 10 и 10·r² > 1.
/// Принимает: отношение. Возвращает: k; None — r ≤ 0. Ошибок нет: переполнение r² — r за полосой (шаг деления).
pub fn power_of_ten(r: Decimal) -> Option<i32> {
    if r <= Decimal::ZERO {
        return None;
    }
    let ten = Decimal::TEN;
    let (mut r, mut k) = (r, 0i32);
    // Диапазон Decimal — 28 знаков в обе стороны; дальше степень не растёт.
    for _ in 0..=Decimal::MAX_SCALE * 2 {
        match r.checked_mul(r) {
            None => {
                r /= ten;
                k += 1;
            }
            Some(sq) if sq >= ten => {
                r /= ten;
                k += 1;
            }
            // sq < 10: sq · 10 < 100 — без переполнения.
            Some(sq) if sq * ten > Decimal::ONE => return Some(k),
            Some(_) => {
                r *= ten;
                k -= 1;
            }
        }
    }
    Some(k)
}

/// Что делает: подсказка числа для venue.ticker_units по степени расхождения: виновник — площадка продажи — 10^k;
/// площадка покупки — 10^−k. Принимает: k, сторону виновника. Возвращает: число токенов в единице тикера. Ошибок нет.
pub fn hint(k: i32, side: Side) -> Decimal {
    let k = if side == Side::Sell { k } else { -k };
    let mut n = Decimal::ONE;
    for _ in 0..k.unsigned_abs() {
        n = if k > 0 { n.checked_mul(Decimal::TEN).unwrap_or(n) } else { n / Decimal::TEN };
    }
    n.normalize()
}

/// Что делает: проверка цен сигнала направления. Принимает: ядро, направление, цены. Возвращает: те же цены или причину
/// «нет цены» вида UnitUnconfirmed. Ошибок сверх причины нет. Только память (журнал и уведомление — фоном).
pub fn check(core: &Core, d: &Direction, p: Prices) -> Result<Prices, NoPriceReason> {
    if p.buy <= Decimal::ZERO || p.sell <= Decimal::ZERO {
        return Ok(p);
    }
    let r = p.sell.checked_div(p.buy).unwrap_or(Decimal::MAX);
    let Some(k) = power_of_ten(r).filter(|k| *k != 0) else {
        // Горячий путь: замок записи — только если у направления был отказ.
        if rd(&core.inner.units561.told).contains(d) {
            wr(&core.inner.units561.told).remove(d);
        }
        return Ok(p);
    };
    for (side, v) in [(Side::Buy, &d.buy_on), (Side::Sell, &d.sell_on)] {
        let owner = match super::ticker_unit::basis(core, v, &d.asset) {
            Some(Basis::Unconfirmed | Basis::Unknown) => false,
            Some(Basis::Owner(n)) if n != Decimal::ONE => true,
            _ => continue,
        };
        let ticker = super::ticker_units::venue_ticker(core, v, &d.asset)
            .unwrap_or_else(|| d.asset.ticker.clone());
        let n = hint(k, side);
        let text = if owner {
            format!(
                "единица тикера {ticker} на {} из venue.ticker_units не сходится с ценами (~10^{k}) — проверьте число",
                v.0
            )
        } else {
            format!(
                "единица тикера {ticker} на {} не подтверждена, цены расходятся в ~10^{k} раз — задайте venue.ticker_units (по ценам: {ticker}={n})",
                v.0
            )
        };
        tell(core, d, v, &text);
        return Err(NoPriceReason::own(OwnKind::UnitUnconfirmed, Some(side), Some(v), text));
    }
    Ok(p)
}

/// Что делает: первый отказ направления — запись журнала core.unit; первый отказ пары монета + биржа за запуск —
/// уведомление coin.ticker_unit. Принимает: ядро, направление, площадку-виновника, текст. Ошибок нет.
fn tell(core: &Core, d: &Direction, v: &VenueId, text: &str) {
    if !wr(&core.inner.units561.told).insert(d.clone()) {
        return;
    }
    let first = lk(&core.inner.units561.notified).insert((d.asset.clone(), v.clone()));
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let core = core.clone();
    let venue = v.0.clone();
    let text = format!(
        "{} {} → {}: {text}",
        d.asset.ticker, d.buy_on.0, d.sell_on.0
    );
    rt.spawn(async move {
        let deps = &core.inner.deps;
        deps.log(Level::Warn, "core.unit", Some(&venue), text.clone(), None)
            .await;
        if first {
            deps.notify(EVENT, Some(&venue), &text).await;
        }
    });
}

#[cfg(test)]
#[path = "ticker_unit_tests.rs"]
mod tests;
