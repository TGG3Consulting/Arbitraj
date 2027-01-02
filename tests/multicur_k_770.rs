//! Файл: tests/multicur_k_770.rs
//! Что проверяет: решение 770, П1.2 (С11, К32, К33) — коэффициент валюты биржи (core/cash_rate_job.rs, cash_rate.rs, cash_unit.rs):
//! - запуск — с первого годного кадра пары обмена; дальше раз в период; у каждой биржи свой; перевёрнутая пара — обратное число;
//! - галочка — число человека, автоматика молчит; сняли — последнее автоматическое, затем стакан; без перезапуска;
//! - не удалось — прежний K и причина один раз, повтор по следующему кадру; после перезапуска — сохранённый;
//! - экран называет каждую валюту, которой K нужен, и причину; торги парой обмена остановлены — не «пары нет»; пары нет — одно уведомление, и
//!   когда действует прежний K; валюта списка одна и она же валюта сети — K не нужен (критик П1.2, О1, О2, М1–М4, М6, М7);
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
use arb::core::types::{Asset, Cash, OrderBook, PriceLevel, Side, VenueId};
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
    let core = bare(name).await;
    // Пары и стаканы записи прошлого — стакан давно не годен.
    pairs(&core, "bingx", vec![("RWA", Cash::Base), ("USDC", Cash::Base)]);
    pairs(&core, "poloniex", vec![("USDT", Cash::Named("USDC".into()))]);
    core
}

/// То же, а пар обмена биржи ещё не сообщили.
async fn bare(name: &str) -> Core {
    let core = core(name).await;
    core.inner.kinds.write().unwrap().push((v("poloniex"), VenueKind::Cex));
    for venue in ["bingx", "poloniex"] {
        set(&core, venue, "venue.quote_asset", Some(json!("USDT"))).await;
        set(&core, venue, "venue.enabled", Some(json!(true))).await;
        set(&core, venue, "venue.book_stale_ms", Some(json!(60_000))).await;
        list(&core, venue, Some(json!(["USDT", "USDC"]))).await;
    }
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
        main: vec![],
        sell: "USDC".into(),
        dex_out: None,
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: None, steps: vec![], ways: vec![], moved: None, priors: vec![], swapped: vec![],
    };
    assert_eq!(sum(&Rates::of_deal(&deal)), d("100.082"));
    // Курса нет — ошибка с биржей и валютой, а не сумма 1:1.
    let no = to_unit(Decimal::from(100), &v("bingx"), "FDUSD", &calc).unwrap_err();
    assert_eq!(no.to_string(), "нет K для FDUSD на BingX");
}

/// Ответ биржи о парах подписки применён: в ней были эти валюты.
async fn listed(core: &Core, venue: &str) {
    core.inner.market_tx.send(MarketEvent::Listed { venue: v(venue), loaded: vec!["USDC".into()] }).await.unwrap();
}

/// Причина на экране.
fn shown(core: &Core, venue: &str) -> Value {
    let row = rows(core).into_iter().find(|r| r["venue"] == venue).expect("строка биржи");
    row["rates"][0]["why"].clone()
}

/// Уведомления «нет коэффициента»: в журнале видно каждое — чата у теста нет.
async fn notices(core: &Core) -> usize {
    core.inner.deps.journal.flushed().await;
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.iter().filter(|e| e.message.contains("у биржи нет коэффициента валюты")).count()
}

/// О1: подписки с парой обмена ещё не было — валюта на экране есть, журнала и уведомлений нет; прежняя причина при этом снимается. Биржа
/// выключена — так и сказано.
#[tokio::test]
async fn screen_names_every_currency() {
    let core = bare("k-early").await;
    cash_rate_job::start(&core).await;
    let row = rows(&core).into_iter().find(|r| r["venue"] == "bingx").unwrap();
    assert_eq!((&row["rates"][0]["cur"], &row["rates"][0]["k"]), (&json!("USDC"), &json!(null)));
    assert_eq!(shown(&core, "bingx"), "ждём подписку на пару обмена");
    assert!(told(&core, "bingx").await.is_empty());
    set(&core, "bingx", "venue.quote_k_manual", Some(json!(true))).await;
    until("галочка без числа", || shown(&core, "bingx").as_str().unwrap().contains("числа для USDC нет")).await;
    set(&core, "bingx", "venue.quote_k_manual", Some(json!(false))).await;
    until("прежняя причина снята", || shown(&core, "bingx") == "ждём подписку на пару обмена").await;
    set(&core, "bingx", "venue.enabled", Some(json!(false))).await;
    until("выключена", || shown(&core, "bingx") == "биржа выключена").await;
}

/// М1: пара обмена есть, торги ею остановлены — не «пары нет»: K вернётся сам, человека не зовём.
#[tokio::test]
async fn paused_pair_is_not_missing_pair() {
    let core = bare("k-paused").await;
    cash_rate_job::start(&core).await;
    let mut p = multicur_registry_common::pair("USDC", Cash::Base);
    p.online = false;
    let at = Utc::now();
    core.inner.market_tx.send(multicur_registry_common::pairs_event_at("bingx", vec![p.clone()], vec![], at)).await.unwrap();
    listed(&core, "bingx").await;
    until("остановлена", || shown(&core, "bingx") == "торги парой USDC/USDT на бирже остановлены").await;
    p.online = true;
    core.inner.market_tx.send(multicur_registry_common::pairs_event_at("bingx", vec![p], vec![], at)).await.unwrap();
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("торги открыты", || k(&core, "bingx") == Some(d("1.00082"))).await;
    assert_eq!(notices(&core).await, 0);
}

/// М3 и порядок событий: «пары нет» говорится, только когда ответ о парах этой подписки применён; о потере пары при прежнем K — одно
/// уведомление, K действует.
#[tokio::test]
async fn lost_pair_is_told_once_and_old_k_stays() {
    let core = two("k-lost").await;
    cash_rate_job::start(&core).await;
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("K", || k(&core, "bingx").is_some()).await;
    let table = core.inner.cash_rates.all();
    tokio::time::pause();
    // Пары обмена в новом ответе нет, но последней применённой была подписка без USDC: ответ ещё не о ней.
    let only = || vec![multicur_registry_common::pair("RWA", Cash::Base)];
    core.inner.market_tx.send(multicur_registry_common::pairs_event_at("bingx", only(), vec![], Utc::now())).await.unwrap();
    tokio::time::advance(Duration::from_secs(10_801)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(why(&core, "bingx"), None, "рано");
    listed(&core, "bingx").await;
    until("пары нет", || why(&core, "bingx").is_some()).await;
    tokio::time::resume();
    assert_eq!(why(&core, "bingx").unwrap(), "пары USDC/USDT у биржи нет, задайте K вручную");
    for _ in 0..3 {
        arb::core::rebuild::rebuild(&core).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!((k(&core, "bingx"), notices(&core).await), (Some(d("1.00082")), 1));
    // Ничего не изменилось — таблица та же самая, а не её копия.
    assert!(std::sync::Arc::ptr_eq(&table, &core.inner.cash_rates.all()));
}

/// Одна сторона стакана, перекрещенные цены — кадр не берётся; следующий годный — берётся.
#[tokio::test]
async fn broken_book_is_not_taken() {
    let core = two("k-broken").await;
    cash_rate_job::start(&core).await;
    for (bid, ask) in [(Some("1.0001"), None), (None, Some("1.0002")), (Some("1.0003"), Some("1.0001"))] {
        let row = |p: Option<&str>| p.map(|p| PriceLevel { price: d(p), qty: Decimal::ONE }).into_iter().collect::<Vec<_>>();
        let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
        let b = OrderBook { venue: v("bingx"), asset, bids: row(bid), asks: row(ask), exchange_time: None, received_at: Utc::now(), cash: Cash::Base };
        core.inner.market_tx.send(MarketEvent::Book(b)).await.unwrap();
        // Причина у всех трёх одна: ждать надо сам кадр, а не её.
        let best = |side| arb::core::ask::own_best(&core.inner.market.read().unwrap(), &v("bingx"), "USDC", &Cash::Base, side).map(|p| p.get());
        until("кадр применён", || (best(Side::Sell), best(Side::Buy)) == (bid.map(d), ask.map(d))).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(why(&core, "bingx").is_some_and(|w| w.contains("негоден")), "{bid:?} {ask:?}");
        assert_eq!(k(&core, "bingx"), None);
    }
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("годный", || k(&core, "bingx") == Some(d("1.00082"))).await;
}

/// Биржу выключили и включили: K прежний; срок вышел — обновляется первым годным кадром после включения.
#[tokio::test]
async fn switched_off_exchange_keeps_k() {
    let core = two("k-switch").await;
    cash_rate_job::start(&core).await;
    feed(&core, "bingx", recorded("bingx"), 0).await;
    until("K", || k(&core, "bingx").is_some()).await;
    set(&core, "bingx", "venue.enabled", Some(json!(false))).await;
    feed(&core, "bingx", later(), 120).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10_801)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    tokio::time::resume();
    assert_eq!((k(&core, "bingx"), why(&core, "bingx")), (Some(d("1.00082")), None), "выключена — задача молчит");
    set(&core, "bingx", "venue.enabled", Some(json!(true))).await;
    until("стакан старый", || why(&core, "bingx").is_some()).await;
    feed(&core, "bingx", later(), 0).await;
    until("обновился", || k(&core, "bingx") == Some(d("0.99985"))).await;
}

/// М6: валюта списка одна и она же валюта сети — переводить нечего; добавили вторую — K нужен.
#[tokio::test]
async fn single_net_currency_needs_no_k() {
    use arb::core::quotes::need_k;
    let core = bare("k-need").await;
    core.inner.kinds.write().unwrap().push((v("bsc_dex"), VenueKind::Dex));
    set(&core, "bsc_dex", "venue.enabled", Some(json!(true))).await;
    set(&core, "bsc_dex", "venue.quote_asset", Some(json!("USDC"))).await;
    set(&core, "bsc_dex", "dex.net_currency", Some(json!("USDC"))).await;
    set(&core, "gate", "venue.quote_asset", Some(json!("USDC"))).await;
    list(&core, "gate", Some(json!(["USDC"]))).await;
    assert_eq!(need_k(&core, &v("gate")), Vec::<String>::new());
    cash_rate_job::start(&core).await;
    listed(&core, "gate").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(told(&core, "gate").await.is_empty() && !rows(&core).iter().any(|r| r["venue"] == "gate"));
    list(&core, "gate", Some(json!(["USDC", "USDT"]))).await;
    assert_eq!(need_k(&core, &v("gate")), ["USDC"]);
    // Список — одна валюта, но не валюта сети: без K её не пересчитать.
    assert_eq!(need_k(&core, &v("bingx")), ["USDC"]);
    list(&core, "bingx", Some(json!(["USDT"]))).await;
    assert_eq!(need_k(&core, &v("bingx")), ["USDC"]);
}

/// М4: пара перевёрнута, а USDT на этой бирже — монета справочника: её кадр задачу K всё равно будит. Первый кадр пары сам вызывает пересборку и
/// этим будит задачу — поэтому проверяется второй срок.
#[tokio::test]
async fn frame_of_usdt_coin_reaches_job() {
    let core = two("k-usdt-coin").await;
    cash_rate_job::start(&core).await;
    feed(&core, "poloniex", recorded("poloniex"), 0).await;
    until("первый K", || k(&core, "poloniex").is_some()).await;
    feed(&core, "poloniex", later(), 120).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10_801)).await;
    until("стакан старый", || why(&core, "poloniex").is_some()).await;
    tokio::time::resume();
    // Начатые пересборки закончились: ни карту тикеров, ни задачу они больше не тронут.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let coin = Asset { chain: None, ticker: "USDT".into(), contract: Some("0x55d398326f99059ff775485246999027b3197955".parse().unwrap()) };
    core.inner.tickers.write().unwrap().map.insert((v("poloniex"), "USDT".into()), coin);
    feed(&core, "poloniex", later(), 0).await;
    until("второй K", || k(&core, "poloniex") == Some(Decimal::ONE / d("0.99985"))).await;
}

/// Критик О4/О5, М7: K есть, но старше своего срока, а подписки с парой обмена нет — на экране причина, а не молчание.
#[tokio::test]
async fn old_k_without_subscription_has_a_reason() {
    let first = two("k-old").await;
    cash_rate_job::start(&first).await;
    feed(&first, "bingx", recorded("bingx"), 0).await;
    until("K", || k(&first, "bingx").is_some()).await;
    assert_eq!(shown(&first, "bingx"), Value::Null, "свежий — причины нет");
    set(&first, "bingx", "venue.quote_k_refresh_s", Some(json!(1))).await;
    first.inner.deps.db.ledger().write(|_| Ok(())).await.unwrap();
    let again = Core::start(first.inner.deps.clone()).await;
    *again.inner.kinds.write().unwrap() = first.inner.kinds.read().unwrap().clone();
    cash_rate_job::start(&again).await;
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert_eq!((k(&again, "bingx"), shown(&again, "bingx")), (Some(d("1.00082")), json!("ждём подписку на пару обмена")));
}
