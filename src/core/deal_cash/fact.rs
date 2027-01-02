//! Файл: core/deal_cash/fact.rs
//! Что делает: решение 770, таблица 4.3 проекта — факт исполнения сделки в валюте сети D. Цену пары, выручку, комиссию и затраты возврата
//! переводят только эти функции, по K снимка сделки (Deal.cash) и один раз; настроек и нынешних K они не читают.
//! - value, value_in, fill_price, buy_price, sold_value, net_value, fee_value, usdt_value — в D; bought — «вложено»;
//! - price_at, pair_at — цена покупки в валюте пары места: для правил биржи; name — валюта сырой суммы для подписи;
//! - uncounted — комиссия, которую не посчитать (монета не названа, K нет): пометка сделки, итог неточный; unvalued — то же для суммы второй валюты без снимка.
//!
//! Снимка нет и валюта основная — число возвращается как есть, без единого вычисления. Вторая валюта без снимка и K нет — ошибка, а не 1:1.
//! Кто вызывает: fills.rs, proceeds_ledger.rs, deal_return_cost.rs и места таблицы 4.3 — список в tests/money_sums_guard_770.rs.
//! От чего зависит: deal_cash.rs, cash_unit.rs (перевод), cash_rate.rs (единица расчёта), relay_owner.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::cash_rate;
use crate::core::cash_unit::NoRate;
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::{Cash, Side, TradeResult, Unit, VenueId};
use crate::settings::venue_quotes::{K_MEASURE, label};

/// Единица сделки, которой принадлежит перегон с этим ID (relay_owner.rs). None — сделки нет или валюта у неё одна. Замок сделок — коротко. Ошибок нет.
pub fn unit_of_relay(core: &Core, id: &str) -> Option<Unit> {
    let deal = {
        let deals = lk(&core.inner.deals);
        crate::core::relay_owner::owner(deals.keys(), id).and_then(|k| deals.get(&k)).filter(|d| d.cash.is_some()).cloned()
    }?;
    cash_rate::unit_of_deal(core, &deal)
}

/// Сумма в валюте пары площадки → в D. Снимка нет: основная валюта — как есть, другая — ошибка. Ошибки: NoRate.
pub fn value(deal: &Deal, venue: &VenueId, cash: &Cash, sum: Decimal) -> Result<Decimal, NoRate> {
    match (&deal.cash, cash) {
        (Some(c), _) => c.to_unit(venue, c.name(venue, cash)?, sum),
        (None, Cash::Base) => Ok(sum),
        (None, Cash::Named(t)) => Err(NoRate { venue: venue.clone(), cur: t.to_string(), net: None }),
        (None, Cash::Token(x)) => Err(NoRate { venue: venue.clone(), cur: x.0.to_string(), net: None }),
    }
}

/// Сумма валюты с этим тикером → в D (часть возврата). Снимка нет — как есть. Ошибки: NoRate.
pub fn value_in(deal: &Deal, venue: &VenueId, cur: Option<&str>, sum: Decimal) -> Result<Decimal, NoRate> {
    match (&deal.cash, cur) {
        (Some(c), Some(cur)) => c.to_unit(venue, cur, sum),
        (Some(c), None) => c.to_unit(venue, c.main(venue)?, sum),
        (None, _) => Ok(sum),
    }
}

/// Цена исполнения в D. K нет — цена пары: у такой сделки сумма ждёт K, итогом она не закрывается. Ошибок нет.
pub fn fill_price(deal: &Deal, r: &TradeResult) -> Decimal {
    value(deal, &r.request.venue, &r.request.cash, r.avg_price).unwrap_or(r.avg_price)
}

/// Цена покупки монеты в D. None — факта покупки нет. Ошибок нет.
pub fn buy_price(deal: &Deal) -> Option<Decimal> {
    deal.buy.as_ref().map(|b| fill_price(deal, b))
}

/// Что делает: за что сделка продаёт монету там, где она лежит (deal.at), — одна пара у котировки, правил, ордера и отметки ордера. Снимка валют нет — основная; на DEX по плану
/// возврата — монета сети R с адресом, а если за неё не вышло — валюта сети (sell_for.rs); иначе — пара сделки на этой площадке или другая, в которую уходит ордер (sell_pair.rs). Только запись сделки. Ошибок нет.
pub fn sold_at(deal: &Deal) -> Cash {
    match planned(deal) {
        Cash::Token(_) if deal.sale_for.net => Cash::Base,
        // Продаём в другой паре этой биржи (sell_pair.rs).
        cash => deal.sale_for.pair.as_ref().filter(|(at, _)| *at == deal.at).map_or(cash, |x| x.1.clone()),
    }
}

/// То же по плану сделки, что бы ни вышло с ордером. Ошибок нет.
pub fn planned(deal: &Deal) -> Cash {
    planned_at(deal, &deal.at)
}

/// За что сделка продаст монету на площадке `venue`, когда монета будет там. Ошибок нет.
pub fn planned_at(deal: &Deal, venue: &VenueId) -> Cash {
    let Some(cash) = deal.cash.as_ref() else { return Cash::Base };
    let r = cash.dex_out.as_ref().filter(|_| *venue == deal.direction.sell_on);
    match r.and_then(|r| Some((r.ticker.as_str(), r.contract?))) {
        Some((t, contract)) => Cash::Token(Box::new((t.into(), contract))),
        None => pair_at(deal, venue),
    }
}

/// Что делает: сколько единиц валюты сети стоит единица того, за что сделка продаёт (sold_at), — по тем же курсам, что у котировки продажи
/// (cash_rate.rs unit_of_deal). 1 — снимка нет или валюта та же. Ошибки: NoRate — такой продаже откажет и котировка.
pub fn sold_rate(core: &Core, deal: &Deal) -> Result<Decimal, NoRate> {
    let Some(unit) = cash_rate::unit_of_deal(core, deal) else { return Ok(Decimal::ONE) };
    Ok(unit.ratio(&deal.at, &sold_at(deal))?.unwrap_or(Decimal::ONE))
}

/// Что делает: граница продажи (пере-замер DEX, цена порога биржи) — в валюту, за которую продаём: по курсу котировки `q`, по которой решили; она его не помнит — по
/// нынешним курсам сделки. Ошибки: текст — курса нет совсем: без границы ордер не ставится.
pub fn floor_in_pair(core: &Core, deal: &Deal, q: &crate::core::types::Quote, floor: Option<crate::core::types::Remeasure>) -> Result<Option<crate::core::types::Remeasure>, String> {
    let Some(floor) = floor else { return Ok(None) };
    let rate = match q.rate() {
        Some(x) => Ok(x),
        None => sold_rate(core, deal).map_err(|no| no.cur),
    };
    let rate = rate.and_then(|x| if x > Decimal::ZERO { Ok(x) } else { Err(q.raw.as_ref().map(|r| r.cur.clone()).unwrap_or_default()) });
    let no = |cur: String| format!("курсы сделки не записаны ({cur} на {}) — продайте вручную или заберите сделку", crate::notify::human::venue(&deal.at.0));
    rate.map(|x| Some(floor.paid_in(x))).map_err(no)
}

/// Пара сделки на этой площадке: на площадке покупки — валюта покупки, на площадке продажи — валюта продажи, на третьей — та, за которую туда перегнали (DealCash.moved);
/// иначе основная. Ошибок нет.
pub fn pair_at(deal: &Deal, venue: &VenueId) -> Cash {
    let d = &deal.direction;
    if venue == &d.sell_on {
        return d.sell_cash.clone();
    }
    if venue == &d.buy_on {
        return d.buy_cash.clone();
    }
    let Some(cash) = &deal.cash else { return Cash::Base };
    let moved = cash.moved.as_ref().filter(|(at, _)| at == venue);
    // Подпись — по основной валюте из снимка сделки: она и есть та, с которой туда везли.
    moved.map_or(Cash::Base, |(_, cur)| label(cash.main(venue).unwrap_or_default(), cur))
}

/// Цена покупки в валюте пары `cash` площадки — для правил биржи: минимум ордера у пары в её валюте. None — факта покупки нет. K нет — цена
/// покупки как есть. Ошибок нет.
pub fn price_at(deal: &Deal, venue: &VenueId, cash: &Cash) -> Option<Decimal> {
    let b = deal.buy.as_ref()?;
    let Some(c) = &deal.cash else {
        return Some(b.avg_price);
    };
    let cur = |v: &VenueId, x: &Cash| c.name(v, x).map(str::to_string);
    let same = cur(&b.request.venue, &b.request.cash) == cur(venue, cash);
    let one = value(deal, venue, cash, Decimal::ONE).ok().filter(|x| !same && !x.is_zero());
    Some(one.map_or(b.avg_price, |x| fill_price(deal, b) / x))
}

/// Выручка исполнения в D, до комиссии. Ошибки: NoRate.
pub fn sold_value(deal: &Deal, r: &TradeResult) -> Result<Decimal, NoRate> {
    value(deal, &r.request.venue, &r.request.cash, r.filled_qty * r.avg_price)
}

/// Комиссия, взятая деньгами, в D: валюта с этим тикером и есть D или у неё есть K входа. None — это не деньги сделки: её цена — живая
/// (fills.rs). Тикер — как назвала биржа. Ошибок нет.
pub fn fee_value(deal: &Deal, venue: &VenueId, ticker: &str, amount: Decimal) -> Option<Decimal> {
    deal.cash.as_ref()?.to_unit(venue, ticker, amount).ok()
}

/// Сумма в USDT, названная документацией площадки (баллы HTX), в D. Снимка нет — как есть. K нет — не учтена, с пометкой. Ошибок нет.
pub fn usdt_value(deal: &mut Deal, venue: &VenueId, amount: Decimal) -> Decimal {
    match value_in(deal, venue, Some(K_MEASURE), amount) {
        Ok(x) => x,
        Err(no) => {
            uncounted(deal, format!("{} {K_MEASURE}: {no}", amount.normalize()));
            Decimal::ZERO
        }
    }
}

/// Комиссия, которой нет в итоге: пометка сделки и строка хронологии. Итог с ней — неточный (deal_text.rs, ledger.rs). Ошибок нет.
pub fn uncounted(deal: &mut Deal, what: String) {
    deal.note(format!("Комиссия не учтена: {what} — итог сделки без неё, неточный"));
    deal.uncounted.push(what);
}

/// Сумма во второй валюте, а снимка валют у сделки нет: в итог не вошла — пометка сделки и строка хронологии. Ошибок нет.
pub fn unvalued(deal: &mut Deal, what: String) {
    deal.note(format!("Сумма не учтена: {what} — итог сделки без неё, неточный"));
    deal.uncounted.push(what);
}

/// Выручка продажи за вычетом комиссий, взятых деньгами, в D. Снимка нет — комиссия только в валюте `quote`, как раньше. Ошибки: NoRate.
pub fn net_value(deal: &Deal, r: &TradeResult, quote: &str) -> Result<Decimal, NoRate> {
    let sum = sold_value(deal, r)?;
    if deal.cash.is_none() {
        return Ok(sum - r.fee_in(quote));
    }
    let fees = r.fees.iter().filter(|f| f.usd.is_none());
    Ok(sum - fees.filter_map(|f| fee_value(deal, &r.request.venue, &f.asset, f.amount)).sum::<Decimal>())
}

/// Валюта сырой суммы исполнения для подписи. None — снимка нет или площадки в нём нет: подпись прежняя (quote_unit.rs). Ошибок нет.
pub fn name(deal: &Deal, venue: &VenueId, cash: &Cash) -> Option<String> {
    deal.cash.as_ref()?.name(venue, cash).ok().map(str::to_string)
}

/// Что делает: купленное — во «вложено» в D. K нет — сумма ждёт его в снимке (proceeds_ledger.rs price_pending). Принимает: сделку,
/// исполнение покупки. Ошибок нет.
pub fn bought(deal: &mut Deal, r: &TradeResult) {
    debug_assert_eq!(r.request.side, Side::Buy);
    match sold_value(deal, r) {
        Ok(x) => deal.invested += x,
        Err(no) => match deal.cash.as_mut() {
            Some(c) => c.unpriced += r.filled_qty * r.avg_price,
            None => unvalued(deal, format!("куплено на {} {}, {no}", (r.filled_qty * r.avg_price).normalize(), no.cur)),
        },
    }
}
