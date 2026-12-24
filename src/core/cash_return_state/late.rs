//! Файл: core/cash_return_state/late.rs
//! Что делает: решение 624 — возврат USDT сделки идёт дольше transfer.max_time_s после того, как площадка приняла вывод:
//! тревога exec.transfer_slow по самой сделке, даже если монета уже в карантине (transfer_watch.rs тогда молчит). Одна на
//! сделку, пока опаздывает хоть одна её часть; дошли все — отбой. Перегон кончился ошибкой — отбоя нет: придёт «не вернулись».
//! Кто вызывает: cash_transfer/clue.rs (begin), cash_relay_retry.rs (end), transfer_watch.rs (tracked).
//! От чего зависит: cash_return_hold.rs (owner_of), cash_return_parts.rs, cash_accepted.rs, settings, notify.
//! Настройки: transfer.max_time_s (по площадке получателя и монете).

use std::collections::HashMap;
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

/// Площадка приняла вывод: срок пошёл. Принимает: ядро, ID перевода, монету. Не возврат сделки или срок не задан — ничего.
pub fn begin(core: &Core, relay: &str, coin: &Asset) {
    let Some(deal) = crate::core::cash_return_hold::owner_of(core, relay) else { return };
    let Some((_, to)) = going(core, &deal, relay) else { return };
    let id = crate::core::coin_key::scope_id(coin);
    let at = At { venue: Some(&to.0), coin: Some(&id) };
    let Ok(max) = core.inner.deps.settings.integer("transfer.max_time_s", at) else { return };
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
    let text = format!("{deal}: возврат {} {ticker} {} → {} идёт дольше {max} с (вывод {relay})", a.qty, a.from.0, to.0);
    deps.log(Level::Warn, "core.usdt_return", Some(&a.from.0), text, None).await;
    deps.notify("exec.transfer_slow", Some(&to.0), &tg).await;
}

/// Перегон кончился. Принимает: ядро, ID перевода, дошёл ли. Ошибок нет.
pub async fn end(core: &Core, relay: &str, ok: bool) {
    let deal = {
        let mut book = lk(&core.inner.usdt_moves.late);
        let Some(x) = book.remove(relay).filter(|x| x.told && ok) else { return };
        if book.values().any(|y| y.deal == x.deal && y.told) {
            return;
        }
        x.deal
    };
    let deps = &core.inner.deps;
    deps.log(Level::Info, "core.usdt_return", None, format!("{deal}: опоздавший возврат USDT дошёл"), None).await;
    let tg = h::Msg::new(h::OK, "Опоздавший возврат USDT дошёл").id(&deal).render();
    deps.notify("exec.transfer_slow", None, &tg).await;
}
