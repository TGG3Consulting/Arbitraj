//! Файл: core/cash_swap/visible.rs
//! Что делает: решение 770, проект 6.3 (п. 2) — сколько денег обмена видно на счёте биржи: прочитанное свободное минус резервы других частей и сделок в этой валюте.
//! Обмены одной валюты на одной бирже стоят в очереди: стоящий впереди не вычитает деньги тех, кто за ним, — иначе двое ждали бы друг друга, когда на счёте на
//! копейку меньше суммы. Отправленный ордер вычитают все: биржа могла ещё не списать деньги.
//! Очередь — по ID сделки (он начинается со времени открытия), затем по номеру части и площадке.
//! Кто вызывает: send.rs, wallet.rs. От чего зависит: cash_return_hold.rs (rows_except), unsettled.rs. Настройки: нет.

use std::collections::HashSet;

use rust_decimal::Decimal;

use crate::core::cash_return_parts::{self as parts, Spot};
use crate::core::cash_return_state::{Change, Swap};
use crate::core::engine::{Core, lk};
use crate::core::types::DexAccountId;

/// Видно для обмена. Принимает: ядро, сделку, её обмен, кошелёк DEX (биржа — None), свободно по чтению биржи. Не меньше 0. Ошибок нет.
pub(super) fn of(core: &Core, deal: &str, c: &Change, acc: Option<&DexAccountId>, free: Decimal) -> Decimal {
    let me = (deal.to_string(), c.spot());
    let behind = behind(core, &me, c);
    let rows = crate::core::cash_return_hold::rows_except(core, &c.at, acc, &c.give, None);
    let others = rows.into_iter().filter(|r| {
        let who = r.spot.clone().map(|spot| (r.deal.clone(), spot));
        who.is_none_or(|who| who != me && !behind.contains(&who))
    });
    (free - others.map(|r| r.amount - r.coming).sum::<Decimal>()).max(Decimal::ZERO)
}

/// Обмены той же валюты на той же бирже без отправленного ордера, которые стоят за `me`. Замок сделок — коротко. Ошибок нет.
fn behind(core: &Core, me: &(String, Spot), c: &Change) -> HashSet<(String, Spot)> {
    let place = |(deal, spot): &(String, Spot)| (deal.clone(), spot.no, spot.at.0.clone());
    let ids = crate::core::unsettled::ids(core);
    let deals = lk(&core.inner.deals);
    let all = ids.iter().filter_map(|id| deals.get(id)).flat_map(|d| parts::all(d).into_iter().filter_map(|p| Some((d.id.clone(), p.swap()?))));
    let waits = |x: &Change| x.at == c.at && x.give == c.give && matches!(x.step, Swap::Ready { .. } | Swap::Refused { .. });
    all.filter(|(_, x)| waits(x)).map(|(id, x)| (id, x.spot())).filter(|who| place(who) > place(me)).collect()
}
