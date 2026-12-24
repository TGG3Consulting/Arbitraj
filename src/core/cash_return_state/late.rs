//! Файл: core/cash_return_state/late.rs
//! Что делает: решение 624 — возврат USDT сделки идёт дольше transfer.max_time_s после того, как площадка приняла вывод:
//! тревога exec.transfer_slow по самой сделке, даже если монета уже в карантине (transfer_watch.rs тогда молчит). Одна на
//! сделку, пока опаздывает хоть одна её часть; дошли все — отбой. Перегон кончился ошибкой — отбоя нет: придёт «не вернулись».
//! Возвраты, поднятые после перезапуска (restart.rs), — под тем же сроком, считая от запуска; тревога и отбой — одни на все.
//! Кто вызывает: cash_transfer/clue.rs (begin), cash_relay_retry.rs (end), restart.rs (resume, ended), transfer_watch.rs (tracked).
//! От чего зависит: cash_return_hold.rs (owner_of), cash_return_parts.rs, cash_accepted.rs, settings, notify.
//! Настройки: transfer.max_time_s (по площадке получателя и монете), без неё — risk.outcome_max_s отправителя.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::cash_accepted::Accepted;
use crate::core::cash_return_parts::get;
use crate::core::engine::{Core, lk};
use crate::core::types::{Asset, VenueId};
use crate::notify::human as h;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::UsdtReturn;
use super::search::Lost;

/// Возвраты в пути: ID перегона → за каким временем следим.
pub type Book = Mutex<HashMap<String, Late>>;

pub struct Late {
    deal: String,
    at: Instant,
    told: bool,
}

/// Принятый вывод части, которая ещё «идёт», и куда он. None — это не возврат сделки. Ошибок нет.
fn going(core: &Core, deal: &str, relay: &str) -> Option<(Accepted, VenueId)> {
    let deals = lk(&core.inner.deals);
    let d = deals.get(deal)?;
    let a = d.usdt_accepted.iter().find(|a| a.relay == relay)?;
    match get(d, Some(&a.from)) {
        Some(UsdtReturn::Pending { to, .. }) => Some((a.clone(), to.clone())),
        _ => None,
    }
}

/// Срок возврата, секунды: transfer.max_time_s получателя и монеты; не задан — risk.outcome_max_s отправителя. None — нет обоих.
fn term(core: &Core, from: &VenueId, to: &VenueId, coin: Option<&Asset>) -> Option<u64> {
    let s = &core.inner.deps.settings;
    let id = coin.map(crate::core::coin_key::scope_id);
    let max = s.integer("transfer.max_time_s", At { venue: Some(&to.0), coin: id.as_deref() });
    max.or_else(|_| s.integer("risk.outcome_max_s", At { venue: Some(&from.0), coin: None })).ok()
}

/// Площадка приняла вывод: срок пошёл. Принимает: ядро, ID перевода, монету. Не возврат сделки или срок не задан — ничего.
pub fn begin(core: &Core, relay: &str, coin: &Asset) {
    let Some(deal) = crate::core::cash_return_hold::owner_of(core, relay) else { return };
    let Some((a, to)) = going(core, &deal, relay) else { return };
    let Some(max) = term(core, &a.from, &to, Some(coin)) else { return };
    let now = Instant::now();
    let mut book = lk(&core.inner.usdt_moves.late);
    let told = book.get(relay).is_some_and(|x| x.told);
    book.insert(relay.to_string(), Late { deal, at: now, told });
    drop(book);
    let (core, relay, ticker) = (core.clone(), relay.to_string(), coin.ticker.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(max)).await;
        fire(&core, &relay, now, max, &ticker).await;
    });
}

/// Следит ли за этим переводом своя тревога. Ошибок нет.
pub fn tracked(core: &Core, relay: &str) -> bool {
    lk(&core.inner.usdt_moves.late).contains_key(relay)
}

async fn fire(core: &Core, relay: &str, at: Instant, max: u64, ticker: &str) {
    let deal = {
        let mut book = lk(&core.inner.usdt_moves.late);
        let Some(x) = book.get_mut(relay).filter(|x| x.at == at && !x.told) else { return };
        x.told = true;
        let deal = x.deal.clone();
        if book.iter().any(|(id, x)| id != relay && x.deal == deal && x.told) {
            return;
        }
        deal
    };
    let Some((a, to)) = going(core, &deal, relay) else { return };
    let mut tg = h::Msg::new(h::WARN, "Возврат USDT идёт дольше срока")
        .line(format!("{} {}", h::amount(a.qty, ticker), h::route(&a.from.0, &to.0)))
        .kv("В пути", format!("больше {max} с"));
    if let Some(t) = &a.clue.sent {
        tg = tg.kv("Вывод", &t.venue_ref);
    }
    if let Some(tx) = &a.clue.tx {
        tg = tg.kv("Транзакция", h::addr(tx));
    }
    let tg = tg.line("Бот ждёт зачисления, второй перевод не шлёт").todo("проверить вывод на площадке").id(&deal).render();
    let deps = &core.inner.deps;
    let text = format!("{deal}: возврат {} {ticker} {} → {} идёт дольше {max} с (вывод {relay})", a.qty.normalize(), a.from.0, to.0);
    deps.log(Level::Warn, "core.usdt_return", Some(&a.from.0), text, None).await;
    deps.notify("exec.transfer_slow", Some(&to.0), &tg).await;
}

/// Возвраты, поднятые после перезапуска: срок — от запуска; к сроку не выяснены — одна тревога на все. Принимает: ядро, выводы.
/// Срок не задан — ничего. Ошибок нет.
pub(super) fn resume(core: &Core, list: &[Lost]) {
    let now = Instant::now();
    let mut terms: BTreeMap<u64, Vec<(String, String)>> = BTreeMap::new();
    for x in list {
        let Some(max) = term(core, &x.from, &x.to, x.clue.coins.as_ref().map(|c| &c.0)) else { continue };
        let row = Late { deal: x.deal.clone(), at: now, told: false };
        lk(&core.inner.usdt_moves.late).insert(x.relay.clone(), row);
        terms.entry(max).or_default().push((x.relay.clone(), x.deal.clone()));
    }
    for (max, list) in terms {
        let core = core.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(max)).await;
            let deals = overdue(&core, &list, now);
            let deps = &core.inner.deps;
            if deals.is_empty() {
                return;
            }
            let text = format!("Возвраты USDT не выяснены за {max} с после перезапуска: {}", deals.join(", "));
            deps.log(Level::Warn, "core.usdt_return", None, text, None).await;
            let head = format!("Возвраты USDT идут дольше срока — {}", deals.len());
            let tg = deals.iter().fold(h::Msg::new(h::WARN, head), |m, d| m.line(d));
            let tg = tg.line("Бот проверяет, дошли ли они, вторых переводов не шлёт").render();
            deps.notify("exec.transfer_slow", None, &tg).await;
        });
    }
}

/// Отмечает опоздавшие и возвращает их сделки. Ошибок нет.
fn overdue(core: &Core, list: &[(String, String)], at: Instant) -> Vec<String> {
    let mut out = vec![];
    for (relay, deal) in list {
        // Часть уже решил человек — не опоздание.
        if going(core, deal, relay).is_none() {
            continue;
        }
        if let Some(x) = lk(&core.inner.usdt_moves.late).get_mut(relay).filter(|x| x.at == at && !x.told) {
            x.told = true;
            out.push(deal.clone());
        }
    }
    out
}

/// Перегон кончился. Принимает: ядро, ID перевода, дошёл ли. Ошибок нет.
pub async fn end(core: &Core, relay: &str, ok: bool) {
    let deal = ended(core, relay, ok);
    caught_up(core, deal.as_slice()).await;
}

/// Снимает перевод со срока. Возвращает: сделку, чей последний опоздавший возврат дошёл, — о ней отбой. Ошибок нет.
pub(super) fn ended(core: &Core, relay: &str, ok: bool) -> Option<String> {
    let mut book = lk(&core.inner.usdt_moves.late);
    let x = book.remove(relay).filter(|x| x.told && ok)?;
    (!book.values().any(|y| y.deal == x.deal && y.told)).then_some(x.deal)
}

/// Отбой — один на все сделки. Пусто — ничего. Ошибок нет.
pub(super) async fn caught_up(core: &Core, deals: &[String]) {
    if deals.is_empty() {
        return;
    }
    let deps = &core.inner.deps;
    let list = deals.join(", ");
    deps.log(Level::Info, "core.usdt_return", None, format!("Опоздавшие возвраты USDT дошли: {list}"), None).await;
    let tg = h::Msg::new(h::OK, "Опоздавший возврат USDT дошёл").line(list).render();
    deps.notify("exec.transfer_slow", None, &tg).await;
}
