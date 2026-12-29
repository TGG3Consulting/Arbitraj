//! Файл: tests/multicur_k_770.rs
//! Что проверяет: решение 770, П1.2 (С11, К32, К33) — коэффициент валюты биржи (core/cash_rate_job.rs, cash_rate.rs, cash_unit.rs):
//! - запуск — с первого годного кадра пары обмена; дальше раз в период; у каждой биржи свой; перевёрнутая пара — обратное число;
//! - галочка — число человека, автоматика молчит; сняли — последнее автоматическое, затем стакан; без перезапуска;
//! - не удалось — прежний K и причина один раз, повтор по следующему кадру; после перезапуска — сохранённый;
//! - без списка валют — ни K, ни записей; расчёт держит один K; идущая сделка — K входа.
//!
//! Стаканы пары обмена — запись 29.12.2026 (tests/data/swap_quotes_2026-12-29); второе и третье значения СОСТАВЛЕНЫ: в записи цена стоит.
//! Время — tokio::time::pause. Настоящий адаптер на том же пути — multicur_k_wired_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_registry_common/live.rs, arb::core.
mod multicur_registry_common;

use std::time::Duration;

use arb::api::quote_k::rows;
use arb::core::cash_rate::{Rate, now};
use arb::core::cash_unit::{Rates, to_unit};
use arb::core::deal_cash::{self, DealCash};
use arb::core::types::{Asset, Cash, OrderBook, PriceLevel, VenueId};
use arb::core::{Core, cash_rate_job, persist};
use arb::gateway::contract::VenueKind;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use chrono::Utc;
use multicur_registry_common::live::{core, list, pairs};
use multicur_registry_common::v;
use rust_decimal::Decimal;
use serde_json::{Value, json};

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Лучшие покупатель и продавец первого записанного кадра.
fn recorded(venue: &str) -> (Decimal, Decimal) {
    let text = std::fs::read_to_string(format!("tests/data/swap_quotes_2026-12-29/{venue}_ws.jsonl")).unwrap();
    let book = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["data"].clone()).find_map(|x| {
        let x = if x.is_array() { x[0].clone() } else { x };
        x["bids"].is_array().then_some(x)
    });
    let book = book.unwrap();
    let side = |k: &str| book[k].as_array().unwrap().iter().map(|l| d(l[0].as_str().unwrap())).collect::<Vec<_>>();
    (side("bids").into_iter().max().unwrap(), side("asks").into_iter().min().unwrap())
}

async fn set(core: &Core, venue: &str, k: &'static str, x: Option<Value>) {
    core.inner.deps.settings.set(k, Scope::Venue(venue.into()), x, "тест").await.unwrap();
}

/// Ядро с BingX (пара USDC/USDT) и Poloniex (пара USDT/USDC); у обеих список USDT, USDC. Задачи K ещё не запущены.
async fn two(name: &str) -> Core {
    let core = core(name).await;
    core.inner.kinds.write().unwrap().push((v("poloniex"), VenueKind::Cex));
    for venue in ["bingx", "poloniex"] {
        set(&core, venue, "venue.quote_asset", Some(json!("USDT"))).await;
        set(&core, venue, "venue.enabled", Some(json!(true))).await;
        set(&core, venue, "venue.book_stale_ms", Some(json!(60_000))).await;
        list(&core, venue, Some(json!(["USDT", "USDC"]))).await;
    }
    // Пары и стаканы записи прошлого — стакан давно не годен.
    pairs(&core, "bingx", vec![("RWA", Cash::Base), ("USDC", Cash::Base)]);
    pairs(&core, "poloniex", vec![("USDT", Cash::Named("USDC".into()))]);
    core
}

/// Кадр пары обмена, полученный `ago` секунд назад, — тем же каналом, что у адаптеров.
async fn feed(core: &Core, venue: &str, (bid, ask): (Decimal, Decimal), ago: i64) {
    let (ticker, cash) = match venue {
        "poloniex" => ("USDT", Cash::Named("USDC".into())),
        "gate" => ("USDC", Cash::Named("USDT".into())),
        _ => ("USDC", Cash::Base),
    };
    let row = |price| vec![PriceLevel { price, qty: Decimal::from(1000) }];
    let b = OrderBook {
        venue: v(venue),
        asset: Asset { chain: None, ticker: ticker.into(), contract: None },
        bids: row(bid),
        asks: row(ask),
        exchange_time: None,
        received_at: Utc::now() - chrono::Duration::seconds(ago),
        cash,
    };
    core.inner.market_tx.send(MarketEvent::Book(b)).await.unwrap();
}

fn rate(core: &Core, venue: &str) -> Option<Rate> {
    core.inner.cash_rates.all().get(&v(venue))?.get("USDC").cloned()
}

fn k(core: &Core, venue: &str) -> Option<Decimal> {
    rate(core, venue).map(|r| r.k)
}

fn why(core: &Core, venue: &str) -> Option<String> {
    core.inner.cash_rates.whys().get(&(venue.to_string(), "USDC".to_string())).cloned()
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..1000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

/// Строки журнала задачи K этой биржи, от первой к последней.
async fn told(core: &Core, venue: &str) -> Vec<String> {
    core.inner.deps.journal.flushed().await;
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    let mine = all.iter().rev().filter(|e| e.kind == "core.quote_k" && e.venue.as_deref() == Some(venue));
    mine.map(|e| e.message.clone()).collect()
}

/// Новые числа: середина 0.99985.
fn later() -> (Decimal, Decimal) {
    (d("0.9998"), d("0.9999"))
}

#[tokio::test]
async fn k_updates_on_start_and_by_period() {
    let core = two("k-period").await;
    cash_rate_job::start(&core).await;
    assert_eq!((k(&core, "bingx"), k(&core, "poloniex")), (None, None));
    feed(&core, "bingx", recorded("bingx"), 0).await;
    feed(&core, "poloniex", recorded("poloniex"), 0).await;
    until("первый кадр", || k(&core, "bingx").is_some() && k(&core, "poloniex").is_some()).await;
    // У каждой биржи свой; у Poloniex пара перевёрнута — число обратное.
    assert_eq!(k(&core, "bingx"), Some(d("1.00082")));
    assert_eq!(k(&core, "poloniex"), Some(Decimal::ONE / d("0.999865")));
    tokio::time::pause();
    feed(&core, "bingx", later(), 0).await;
    tokio::time::advance(Duration::from_secs(10_700)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(k(&core, "bingx"), Some(d("1.00082")), "период не прошёл");
    tokio::time::advance(Duration::from_secs(100)).await;
    until("новый K через период", || k(&core, "bingx") == Some(d("0.99985"))).await;
    tokio::time::resume();
    assert_eq!(rate(&core, "bingx").unwrap().was, Some(d("1.00082")));
    assert_eq!(told(&core, "bingx").await.last().unwrap(), "K USDC на BingX: 1.00082 → 0.99985, стакан USDC/USDT");
}

#[tokio::test]
async fn manual_flag_stops_auto() {
    let core = two("k-manual").await;
    cash_rate_job::start(&core).await;
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("автоматический K", || k(&core, "bingx") == Some(d("1.00082"))).await;
    set(&core, "bingx", "venue.quote_k", Some(json!(["USDC 0.5"]))).await;
    set(&core, "bingx", "venue.quote_k_manual", Some(json!(true))).await;
    until("число человека", || k(&core, "bingx") == Some(d("0.5"))).await;
    assert!(rate(&core, "bingx").unwrap().manual);
    let before = told(&core, "bingx").await;
    tokio::time::pause();
    feed(&core, "bingx", later(), 0).await;
    tokio::time::advance(Duration::from_secs(3 * 10_800)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::resume();
    assert_eq!(k(&core, "bingx"), Some(d("0.5")), "автоматика число человека не трогает");
    assert_eq!(told(&core, "bingx").await, before, "и молчит");
    // Стакан не годен: сняли галочку — последнее автоматическое; кадр пришёл — свежее.
    feed(&core, "bingx", later(), 120).await;
    set(&core, "bingx", "venue.quote_k_manual", Some(json!(false))).await;
    until("последнее автоматическое", || k(&core, "bingx") == Some(d("1.00082")) && !rate(&core, "bingx").unwrap().manual).await;
    feed(&core, "bingx", later(), 0).await;
    until("снова стакан", || k(&core, "bingx") == Some(d("0.99985"))).await;
    // Галочка без числа: K нет, причина названа.
    set(&core, "bingx", "venue.quote_k", None).await;
    set(&core, "bingx", "venue.quote_k_manual", Some(json!(true))).await;
    until("K нет", || k(&core, "bingx").is_none() && why(&core, "bingx").is_some_and(|w| w.contains("числа для USDC нет"))).await;
}

/// Стакан пары обмена застыл: прежний K действует, причина на экране и в журнале — одна, повтор по кадру, а не по таймеру.
#[tokio::test]
async fn failed_update_keeps_old() {
    let core = two("k-stale").await;
    cash_rate_job::start(&core).await;
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("первый K", || k(&core, "bingx").is_some()).await;
    tokio::time::pause();
    feed(&core, "bingx", later(), 120).await;
    tokio::time::advance(Duration::from_secs(10_801)).await;
    until("причина", || why(&core, "bingx").is_some()).await;
    for _ in 0..3 {
        feed(&core, "bingx", later(), 120).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::resume();
    assert_eq!(why(&core, "bingx").unwrap(), "стакан USDC/USDT старше 60000 мс");
    assert_eq!(k(&core, "bingx"), Some(d("1.00082")));
    let shown = rows(&core).into_iter().find(|r| r["venue"] == "bingx").unwrap();
    assert_eq!(shown["rates"][0]["why"], "стакан USDC/USDT старше 60000 мс");
    let stale: Vec<String> = told(&core, "bingx").await.into_iter().filter(|m| m.contains("старше") && m.contains("прежний")).collect();
    assert_eq!(stale, ["K USDC на BingX не обновлён: стакан USDC/USDT старше 60000 мс. Действует прежний 1.00082"]);
    feed(&core, "bingx", later(), 0).await;
    until("следующий кадр", || k(&core, "bingx") == Some(d("0.99985"))).await;
    assert_eq!(why(&core, "bingx"), None);
}

#[tokio::test]
async fn restart_restores_saved() {
    let first = two("k-restart").await;
    cash_rate_job::start(&first).await;
    feed(&first, "bingx", recorded("bingx"), 0).await;
    until("K", || k(&first, "bingx").is_some()).await;
    first.inner.deps.db.ledger().write(|_| Ok(())).await.unwrap();
    // «Перезапуск»: новое ядро на той же базе, кадров ещё нет.
    let again = Core::start(first.inner.deps.clone()).await;
    *again.inner.kinds.write().unwrap() = first.inner.kinds.read().unwrap().clone();
    cash_rate_job::start(&again).await;
    let (old, new) = (rate(&first, "bingx").unwrap(), rate(&again, "bingx").unwrap());
    assert_eq!(new, old, "сохранённый K действует сразу");
    assert_eq!(k(&again, "poloniex"), None, "не получен ни разу");
}

/// Список валют не задан, основная валюта — USDT и USDC: пришли те же кадры, сменили период — ни K, ни причины, ни записи в учёт и журнал.
#[tokio::test]
async fn no_list_no_work() {
    let core = two("k-off").await;
    for venue in ["bingx", "poloniex"] {
        list(&core, venue, None).await;
    }
    // Gate списка не имел: основная USDC, пара обмена USDC/USDT есть.
    for (name, x) in [("venue.quote_asset", json!("USDC")), ("venue.book_stale_ms", json!(60_000))] {
        set(&core, "gate", name, Some(x)).await;
    }
    pairs(&core, "gate", vec![("USDC", Cash::Named("USDT".into()))]);
    cash_rate_job::start(&core).await;
    feed(&core, "bingx", recorded("bingx"), 0).await;
    feed(&core, "poloniex", recorded("poloniex"), 0).await;
    feed(&core, "gate", recorded("bingx"), 0).await;
    set(&core, "bingx", "venue.quote_k_refresh_s", Some(json!(1))).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(core.inner.cash_rates.all().is_empty() && core.inner.cash_rates.whys().is_empty() && rows(&core).is_empty());
    for venue in ["bingx", "poloniex", "gate"] {
        assert!(told(&core, venue).await.is_empty(), "{venue}");
    }
    core.inner.deps.db.ledger().write(|_| Ok(())).await.unwrap();
    assert!(persist::load::<Value>(&core.inner.deps.db, "quote_k").await.unwrap().is_empty());
    // Список задали — K приходит со следующим кадром, без перезапуска.
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    until("K после списка", || k(&core, "bingx") == Some(d("1.00082"))).await;
}

/// Курсы расчёта — снимок: K сменился посреди него — вторая сторона посчитана по прежнему. Идущая сделка считает по K входа.
#[tokio::test]
async fn one_calc_one_k_and_deal_keeps_entry_k() {
    let core = two("k-snap").await;
    cash_rate_job::start(&core).await;
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("K", || k(&core, "bingx").is_some()).await;
    let calc = now(&core, "USDT");
    let entry = rate(&core, "bingx").unwrap();
    set(&core, "bingx", "venue.quote_k", Some(json!(["USDC 0.5"]))).await;
    set(&core, "bingx", "venue.quote_k_manual", Some(json!(true))).await;
    until("новый K", || k(&core, "bingx") == Some(d("0.5"))).await;
    let sum = |r: &Rates| to_unit(Decimal::from(100), &v("bingx"), "USDC", r).unwrap();
    assert_eq!((sum(&calc), sum(&now(&core, "USDT"))), (d("100.08200"), d("50.0")));
    let deal = DealCash {
        unit: "USDT".into(),
        buy: "USDT".into(),
        k: vec![deal_cash::Rate { venue: VenueId("bingx".into()), cur: "USDC".into(), k: entry.k, manual: false, at: entry.at }],
        sell: "USDC".into(),
        dex_out: None,
        back: None,
    };
    assert_eq!(sum(&Rates::of_deal(&deal)), d("100.082"));
    // Курса нет — ошибка с биржей и валютой, а не сумма 1:1.
    let no = to_unit(Decimal::from(100), &v("bingx"), "FDUSD", &calc).unwrap_err();
    assert_eq!(no.to_string(), "нет K для FDUSD на BingX");
}
