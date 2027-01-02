//! Файл: core/ride_marginal.rs
//! Что делает: наша часть продажи после монет своих идущих сделок — разность двух котировок (решение 394, докупка):
//! выручка и пропорциональные затраты — разностью, газ, approve, обёртка, чаевые — одного нашего обмена. Вынесено из
//! ride_quote.rs решением 594 без правок (размер файла); прежний путь ride_quote::marginal — реэкспорт.
//! Кто вызывает: ride_quote.rs (sell_after), tip_reprice_source.rs, return_depth.rs (later), return_depth_book.rs.
//! От чего зависит: core/types (Quote, Cost).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{Cost, CostKind, Quote};

/// Затрата одного обмена, не зависящая от объёма (газ, approve, обёртка, чаевые). Ошибок нет.
fn fixed(k: CostKind) -> bool {
    matches!(
        k,
        CostKind::Gas
            | CostKind::ApproveGas
            | CostKind::TransferGas
            | CostKind::WrapGas
            | CostKind::ChannelTip
    )
}

/// Что делает: наша часть продажи после монет идущих сделок. Принимает: котировку на (ahead + qty), котировку на
/// ahead, наш объём, ahead. Возвращает: Quote на qty: исполнимо = исполнимо полной − ahead (не меньше 0, не больше
/// qty); средняя = (выручка полной − выручка ahead) / исполнимо; затраты — см. шапку; маршрут и время — полной.
/// Решение 666: полная исполнима целиком — исполнимо ровно qty (сумма ahead + qty могла потерять последний знак).
/// Ошибок нет (исполнимо 0 — средняя 0, глубину отсечёт costs.rs).
pub fn marginal(total: &Quote, ahead: &Quote, qty: Decimal, off: Decimal) -> Quote {
    let mut fill = (total.fillable_qty - off).max(Decimal::ZERO).min(qty);
    if fill < qty && total.fillable_qty >= total.qty && ahead.fillable_qty >= off {
        fill = qty;
    }
    let usd = total.avg_price * total.fillable_qty - ahead.avg_price * ahead.fillable_qty;
    // Глубины хватает на ahead (исполнимо ahead = off) — наши монеты ровно fill, их выручка — usd. Не хватает даже на
    // ahead — у полной исполнимо столько же (вся глубина), fill = 0.
    let avg = if fill.is_zero() {
        Decimal::ZERO
    } else {
        (usd / fill).max(Decimal::ZERO)
    };
    let costs = total
        .costs
        .iter()
        .map(|c| {
            if fixed(c.kind) {
                return c.clone();
            }
            let before: Decimal = ahead
                .costs
                .iter()
                .filter(|x| {
                    x.kind == c.kind
                        && x.asset == c.asset
                        && x.in_price == c.in_price
                        && x.step == c.step
                })
                .map(|x| x.amount)
                .sum();
            Cost {
                amount: (c.amount - before).max(Decimal::ZERO),
                ..c.clone()
            }
        })
        .collect();
    Quote {
        qty,
        fillable_qty: fill,
        avg_price: avg,
        costs,
        ..total.clone()
    }
}

/// Что делает: то же для части, которую продадут после `ahead` на самом деле: средняя наших — не выше средней соседей — кто продаёт позже, не продаёт дороже (гасит сдвиг пула между
/// котировками). Решение 770: цена и затраты в валюте пары (raw) — тоже нашей части, а не полной котировки: по ним считают деньги возврата. Ошибок нет.
pub fn later(total: &Quote, ahead: &Quote, qty: Decimal, off: Decimal) -> Quote {
    let part = |t: &Quote, h: &Quote| {
        let q = marginal(t, h, qty, off);
        Quote { avg_price: q.avg_price.min(h.avg_price), ..q }
    };
    let own = |q: &Quote| {
        let r = q.raw.as_ref()?;
        Some(Quote { avg_price: r.avg_price, costs: r.costs.clone(), raw: None, ..q.clone() })
    };
    let mut q = part(total, ahead);
    if let (Some(t), Some(h), Some(raw)) = (own(total), own(ahead), q.raw.as_mut()) {
        let ours = part(&t, &h);
        (raw.avg_price, raw.costs) = (ours.avg_price, ours.costs);
    }
    q
}
