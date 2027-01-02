//! Файл: core/cash_swap/settle.rs
//! Что делает: решение 770, проект 6.3 (п. 7, 8) — итог ордера обмена в сделку: отдано и получено по факту биржи, комиссии — по монетам (в отдаваемой — тоже отдано, в
//! получаемой — вычтено, в третьей — затрата в валюте сети), и конец обмена: дальше вывод полученного или часть вернулась. Итог и следующий шаг — одна запись.
//! Затраты обмена = отдано − получено в валюте сети по K входа + комиссия третьей монетой. K или цены нет — сделка помечена «итог неточный», обмен считается
//! исполненным.
//! Кто вызывает: send.rs, resolve.rs, wallet.rs. От чего зависит: cash_return_state (Change, commit), deal_return_cost.rs (step), deal_cash.rs, fills.rs (usdt_in). Настройки: нет.

use rust_decimal::Decimal;

use crate::core::cash_rate;
use crate::core::cash_return_parts as parts;
use crate::core::cash_return_state::{Change, Swap, Swapped, commit};
use crate::core::deal::Deal;
use crate::core::deal_cash;
use crate::core::deal_return_cost;
use crate::core::engine::{Core, lk};
use crate::core::fills;
use crate::core::types::{Cost, CostKind, Fee, Side, TradeResult};
use crate::notify::human as h;
use crate::settings::venue_quotes::K_MEASURE;
use crate::storage::journal::Level;

use super::run::{Key, LOG, same};

/// Комиссии третьей монетой: сумма в валюте сети и чего не посчитать.
struct Third {
    sum: Decimal,
    lost: Vec<String>,
}

/// Сколько отдано и получено ордером, каждое в своей валюте и с комиссией в ней же, и прочие комиссии. Ошибок нет.
pub(super) fn sums<'a>(r: &'a TradeResult, give: &str, take: &str) -> (Decimal, Decimal, Vec<&'a Fee>) {
    let (qty, sum) = (r.filled_qty, r.filled_qty * r.avg_price);
    let (mut out, mut got) = if r.request.side == Side::Buy { (sum, qty) } else { (qty, sum) };
    let mut others = vec![];
    for f in &r.fees {
        if f.usd.is_none() && f.asset == give {
            out += f.amount;
        } else if f.usd.is_none() && f.asset == take {
            got -= f.amount;
        } else {
            others.push(f);
        }
    }
    (out, got, others)
}

/// Итог ордера `sent` — в сделку. Шаг уже другой — итог засчитан раньше или ордер сочли несуществующим по ответу человека (again.rs heard). Ошибок нет.
pub(super) async fn apply(core: &Core, key: &Key, sent: &Change, r: &TradeResult) {
    let (out, got, others) = sums(r, &sent.give, &sent.take);
    let qty = r.filled_qty;
    let third = third(core, key, sent, &others).await;
    let text = format!("Обмен на {}: {} → {}", h::venue(&sent.at.0), h::amount(out, &sent.give), h::amount(got, &sent.take));
    let done = commit::commit_sure(core, &key.deal, &sent.at, |d| {
        let Some(mut c) = parts::part(d, &key.spot).and_then(|p| p.swap()).filter(|c| same(c, sent)) else {
            return false;
        };
        (c.given, c.got, c.fee) = (c.given + out, c.got + got, c.fee + third.sum);
        c.step = Swap::Ready { why: None };
        if !qty.is_zero() {
            c.burnt = 0;
            if let (Some(cash), Some(block)) = (d.cash.as_mut(), r.chain.as_ref().and_then(|t| t.block)) {
                cash.swapped.retain(|x| (&x.from, x.no, &x.at) != (&key.spot.at, key.spot.no, &sent.at));
                cash.swapped.push(Swapped { from: key.spot.at.clone(), at: sent.at.clone(), no: key.spot.no, block });
            }
        }
        third.lost.iter().for_each(|what| deal_cash::uncounted(d, what.clone()));
        if !qty.is_zero() {
            d.note(text.clone());
        }
        if c.left().is_zero() {
            close(d, c);
        } else {
            parts::put(d, c.into());
        }
        true
    });
    let done = done.await;
    if done == Some(true) {
        let text = format!("Сделка {}: {text}, ордер {}", key.deal, r.venue_ref);
        core.inner.deps.log(Level::Info, LOG, Some(&sent.at.0), text, None).await;
        super::again::start(core, &key.deal);
        onward(core, key);
    } else if done == Some(false) && !qty.is_zero() {
        super::again::heard(core, key, sent, r).await;
    }
}

/// Обмен закончен, и деньги едут дальше — вывод полученного: начнётся после записи в базу (cash_return_unasked.rs). Ошибок нет.
pub(super) fn onward(core: &Core, key: &Key) {
    crate::core::cash_return_unasked::received(core, &key.deal, &key.spot);
}

/// Остаток менять незачем: обмен закончен, остаток записан. Принимает: ядро, часть, обмен, почему. Шаг уже другой — ничего. Ошибок нет.
pub(super) async fn finish(core: &Core, key: &Key, was: &Change, why: &str) {
    commit::commit_sure(core, &key.deal, &was.at, |d| {
        if let Some(c) = parts::part(d, &key.spot).and_then(|p| p.swap()).filter(|c| same(c, was)) {
            d.note(format!("Обмен на {} закончен, осталось {}: {why}", h::venue(&c.at.0), h::amount(c.left(), &c.give)));
            close(d, c);
        }
    })
    .await;
    onward(core, key);
}

/// Конец обмена: дальше вывод полученного (его ещё не просили) или часть вернулась. Ошибок нет.
fn close(d: &mut Deal, c: Change) {
    let cost = cost(d, &c);
    if c.goes_on() {
        deal_return_cost::step(d, &c.spot(), cost, Some(c.done()));
        parts::put(d, c.withdraw());
    } else {
        parts::put(d, c.back(cost));
    }
}

/// Затраты обмена в валюте сети. K нет — только комиссия, с пометкой сделки. Ошибок нет.
fn cost(d: &mut Deal, c: &Change) -> Decimal {
    let value = |cur: &str, sum: Decimal| d.cash.as_ref()?.to_unit(&c.at, cur, sum).ok();
    if let (Some(out), Some(got)) = (value(&c.give, c.given), value(&c.take, c.got)) {
        return out - got + c.fee;
    }
    deal_cash::uncounted(d, format!("обмен {} → {} на {}: нет K", c.give, c.take, c.at.0));
    c.fee
}

/// Комиссии, взятые не валютами обмена, — в валюту сети: деньги по K сделки, прочее — по живой цене. Ошибок нет: чего не посчитать — в `lost`.
async fn third(core: &Core, key: &Key, sent: &Change, fees: &[&Fee]) -> Third {
    let mut all = Third { sum: Decimal::ZERO, lost: vec![] };
    if fees.is_empty() {
        return all;
    }
    let deal = lk(&core.inner.deals).get(&key.deal).cloned();
    let Some(deal) = deal else { return all };
    let unit = cash_rate::unit_of_deal(core, &deal);
    for f in fees {
        // Fee.usd — сумма, названная документацией площадки (баллы HTX).
        let (cur, sum) = f.usd.map_or((f.asset.as_str(), f.amount), |usd| (K_MEASURE, usd));
        let live = Cost::new(CostKind::TradeFee, sum, cur, false);
        let value = match deal_cash::fee_value(&deal, &sent.at, cur, sum) {
            Some(x) => Ok(x),
            None if cur.trim().is_empty() => Err("монета не названа".to_string()),
            None => fills::usdt_in(core, &sent.at, "", Decimal::ONE, &live, unit.as_ref()).await,
        };
        match value {
            Ok(x) => all.sum += x,
            Err(why) => {
                let what = format!("{} {cur} за обмен на {}", sum.normalize(), sent.at.0);
                let text = format!("Сделка {}: комиссия {what} не учтена — {why}", key.deal);
                core.inner.deps.log(Level::Warn, LOG, Some(&sent.at.0), text, None).await;
                all.lost.push(what);
            }
        }
    }
    all
}
