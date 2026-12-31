//! Файл: core/cash_return_twin.rs
//! Что делает: решение 770, П6.4 — два вывода возврата, которых биржа не отличит: та же валюта, та же сумма, тот же получатель. Свой ID вывода берут не все биржи
//! (Kraken, Phemex): ответ потерян — вывод ищут по реквизитам, и из двух одинаковых своего не узнать. Поэтому второй не отправляется, пока у первого нет ни номера
//! биржи, ни доказанного исхода; номер есть — второй уходит сразу.
//! - enter — место вывода перед запросом: первый ещё ждёт ответа биржи — ждём события; его исход неизвестен — отказ, вывод не уходил;
//! - exit — вывод зачислен или точно не ушёл: место свободно сразу. Исход неизвестен — место держится, пока о первом не решено (запись его части);
//! - lead — часть, чьего вывода ещё не просили, ведёт одна задача (cash_return_unasked.rs);
//! - unclear — то же до попытки (cash_return_drift.rs verdict): часть «ждёт повтора» с причиной, повторы целы.
//!
//! Только у сделок со снимком валют (Deal.cash): у остальных порядок выводов прежний, проверок нет.
//! Кто вызывает: cash_relay_retry.rs (place, enter, exit), cash_return_unasked.rs (lead), cash_return_drift.rs (unclear, moved), cash_accepted.rs и cash_swap/wake.rs (moved). От чего зависит: cash_accepted.rs,
//! cash_return_parts.rs, cash_return_state (maybe_sent), unsettled.rs, transfers.rs (округление вывода). Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use rust_decimal::Decimal;
use tokio::sync::Notify;

use crate::core::types::{Asset, DexAccountId, VenueId};

use super::cash_return_parts::{self as parts, Spot};
use super::cash_return_state::{UsdtReturn, doubt};
use super::deal::Deal;
use super::engine::{Core, lk};
use super::op_error::OpError;

/// Вывод, каким его видит биржа.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Wire {
    from: VenueId,
    to: VenueId,
    /// Кошелёк DEX — отправитель или получатель; None — его нет.
    acc: Option<DexAccountId>,
    cur: String,
    /// После округления до точности вывода.
    sum: Decimal,
}

/// Чья часть.
pub(super) type Owner = (String, Spot);

/// Место одного вывода: чей он и какой.
pub(super) struct Place {
    me: Owner,
    wire: Wire,
}

/// Выводы возврата, запрошенные этим процессом (Inner.cash_twins).
#[derive(Default)]
pub struct Twins {
    asked: Mutex<HashMap<Wire, Owner>>,
    /// Части, которые до вывода уже ведёт задача.
    leads: Mutex<HashSet<Owner>>,
    pub(super) moved: Notify,
}

/// Место задачи, которая ведёт часть до вывода; кончилась — место свободно.
pub(super) struct Lead {
    core: Core,
    me: Owner,
}

impl Drop for Lead {
    fn drop(&mut self) {
        lk(&self.core.inner.cash_twins.leads).remove(&self.me);
    }
}

/// Взять часть себе. None — её уже ведут. Принимает: ядро, ID сделки, место части. Ошибок нет.
pub(super) fn lead(core: &Core, deal: &str, spot: &Spot) -> Option<Lead> {
    let me = (deal.to_string(), spot.clone());
    lk(&core.inner.cash_twins.leads).insert(me.clone()).then(|| Lead { core: core.clone(), me })
}

/// Почему второму вывода нет.
enum Busy {
    /// Первый ждёт ответа биржи: номер или отказ — вот-вот.
    Asking,
    /// Исход первого неизвестен; причина.
    Unclear(String),
}

impl Twins {
    /// Биржа приняла вывод или сменилась запись сделки: ждущие проверяют снова. Ошибок нет.
    pub(super) fn moved(&self) {
        self.moved.notify_waiters();
    }
}

/// Вывод части. Принимает: ядро, (откуда, куда), кошелёк DEX, монету, сумму до округления. Ошибок нет.
pub(super) fn wire(core: &Core, (from, to): (&VenueId, &VenueId), acc: Option<&DexAccountId>, asset: &Asset, amount: Decimal) -> Wire {
    let sum = super::transfers::floored(core, from, asset, amount);
    Wire { from: from.clone(), to: to.clone(), acc: acc.cloned(), cur: asset.ticker.clone(), sum }
}

/// Место вывода части `spot` сделки `deal`. None — перегон вне сделки или у неё нет снимка валют: проверок нет. Принимает: как wire. Ошибок нет.
pub(super) fn place(core: &Core, deal: Option<&str>, spot: &Spot, way: (&VenueId, &VenueId), acc: Option<&DexAccountId>, asset: &Asset, amount: Decimal) -> Option<Place> {
    let deal = deal?;
    let listed = lk(&core.inner.deals).get(deal).is_some_and(|d| d.cash.is_some());
    listed.then(|| Place { me: (deal.to_string(), spot.clone()), wire: wire(core, way, acc, asset, amount) })
}

/// Занять место вывода перед запросом. Принимает: ядро, место, монету вывода. Ошибки: исход такого же вывода неизвестен — запроса не было.
pub(super) async fn enter(core: &Core, Place { me, wire: w }: &Place, asset: &Asset) -> Result<(), OpError> {
    loop {
        let moved = core.inner.cash_twins.moved.notified();
        tokio::pin!(moved);
        // Записаться — до проверки: событие после неё уже разбудит.
        moved.as_mut().enable();
        match take(core, me, w, asset) {
            Ok(()) => return Ok(()),
            Err(Busy::Asking) => moved.await,
            Err(Busy::Unclear(why)) => return Err(OpError::from(why)),
        }
    }
}

/// Вывод кончился; `failed` — его ошибка. Исход неизвестен — место держится: о нём скажет запись части. Ошибок нет.
pub(super) fn exit(core: &Core, Place { me, wire: w }: &Place, failed: Option<&OpError>) {
    if failed.is_some_and(doubt::maybe) {
        return;
    }
    {
        let mut asked = lk(&core.inner.cash_twins.asked);
        if asked.get(w) == Some(me) {
            asked.remove(w);
        }
    }
    core.inner.cash_twins.moved();
}

/// Место свободно — оно наше. Ошибки: кем занято.
fn take(core: &Core, me: &Owner, w: &Wire, asset: &Asset) -> Result<(), Busy> {
    // Замки — по порядку: место, затем сделки.
    let mut asked = lk(&core.inner.cash_twins.asked);
    if let Some((deal, spot)) = asked.get(w).filter(|x| *x != me)
        && lk(&core.inner.deals).get(deal).and_then(|d| Some((d, parts::part(d, spot)?))).is_some_and(|(d, p)| p.moving().is_some() && !numbered(d, p))
    {
        return Err(Busy::Asking);
    }
    // Под тем же замком и после первого вопроса: «идёт» могло стать «мог уйти» только между ними, а новый вывод места ещё не займёт.
    if let Some(why) = unclear(core, me, w, asset) {
        return Err(Busy::Unclear(why));
    }
    asked.insert(w.clone(), me.clone());
    Ok(())
}

/// Есть ли у вывода части номер биржи. Ошибок нет.
fn numbered(d: &Deal, p: &UsdtReturn) -> bool {
    d.usdt_accepted.iter().any(|a| a.is_of(p))
}

/// Такой же вывод другой части, о котором неизвестно, ушёл ли он: причина ждать. None — таких нет. Только память. Ошибок нет.
pub(super) fn unclear(core: &Core, me: &Owner, w: &Wire, asset: &Asset) -> Option<String> {
    let main = super::quote_unit::of(core, &w.from);
    let same_wallet = |d: &Deal| w.acc.is_none() || d.dex_account.is_none() || d.dex_account == w.acc;
    let mut like: Vec<(String, Decimal)> = vec![];
    {
        let ids = super::unsettled::ids(core);
        let deals = lk(&core.inner.deals);
        for d in ids.iter().filter_map(|id| deals.get(id)).filter(|d| d.direction.buy_on == w.to && same_wallet(d)) {
            for p in parts::all(d).into_iter().filter(|p| p.venue() == &w.from && p.cur().unwrap_or(&main) == w.cur) {
                if (d.id != me.0 || p.spot() != me.1) && p.swap().is_none() && doubt::maybe_sent(p) && !numbered(d, p) {
                    like.push((d.id.clone(), p.amount()));
                }
            }
        }
    }
    // Округление читает справочник сетей: вне замка сделок.
    let (id, sum) = like.into_iter().find(|(_, sum)| super::transfers::floored(core, &w.from, asset, *sum) == w.sum)?;
    Some(format!(
        "{}: такой же вывод {} {} сделки {id} мог уйти, номера у него нет — второй биржа от него не отличит. Решите о первом в записи «USDT не вернулись», этот уйдёт сам",
        w.from.0,
        sum.normalize(),
        w.cur
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::closed_flow_tests::stand;
    use crate::core::stack_depth::on_worker;
    use crate::gateway::errors::{ErrorCode, GatewayError};

    /// Вывод зачислен или точно не ушёл — записи о месте не остаётся; исход неизвестен — остаётся: о нём решит запись части.
    #[test]
    fn place_is_cleaned_after_the_answer() {
        on_worker(async {
            let (core, _dex) = stand("twin770").await;
            let v = |x: &str| VenueId(x.into());
            let asset = Asset { ticker: "USDC".into(), chain: None, contract: None };
            let wire = Wire { from: v("mexc"), to: v("bingx"), acc: None, cur: "USDC".into(), sum: Decimal::ONE_HUNDRED };
            let place = Place { me: ("д770-место".into(), Spot::from(&v("mexc"))), wire };
            let error = |code| OpError::from(&GatewayError::new(code, None, "составлено"));
            let kept = || lk(&core.inner.cash_twins.asked).len();
            for (failed, left) in [(None, 0), (Some(error(ErrorCode::InsufficientBalance)), 0), (Some(error(ErrorCode::OutcomeUnknown)), 1)] {
                assert!(take(&core, &place.me, &place.wire, &asset).is_ok());
                assert_eq!(kept(), 1, "место занято");
                exit(&core, &place, failed.as_ref());
                assert_eq!(kept(), left, "{failed:?}");
            }
        });
    }
}
