//! Файл: tests/off_venue_ticker_o5.rs
//! Что проверяет: тикер монеты незаконченной сделки на её бирже не теряется (core/ticker_kept.rs; решение судьи О5 по критику П3.2 решения 770 —
//! ошибка старая, у всех ботов): биржу выключили и справочник пересобран целиком; бот перезапущен с выключенной биржей; перезапущен, а
//! справочник сетей биржи ещё не пришёл. Справочник биржи важнее сохранённого: новое имя берётся, занятое другой монетой — нет. Сделок нет —
//! в учёт ничего не пишется; сделка начата до этой сборки — показное имя, как раньше, и одно предупреждение — но не пока сети биржи не пришли.
//! Учёт не прочитан — запись не меняется; монеты у человека тикер держат, остановленная сделка без монет — нет (критик О4/О5, М2–М5).
//! Монета — RWA записи (один адрес у BingX и Gate); имена NMT и NETMIND ПОДСТАВЛЕНЫ в запись сетей: живой случай — та же пара имён.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_registry_common, arb::core.
mod multicur_registry_common;

use std::sync::Arc;

use arb::core::deal::{Deal, Step};
use arb::core::rebuild::rebuild;
use arb::core::types::*;
use arb::core::{Core, feed_hold, persist, unsettled, venue_ticker};
use arb::settings::scope::Scope;
use multicur_registry_common::live::{core, kinds, pairs};
use multicur_registry_common::{networks, v};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Имена монеты у бирж.
const NAMES: [(&str, &str); 2] = [("bingx", "NMT"), ("gate", "NETMIND")];

/// Справочник сетей биржи: одна монета под этим именем и USDT; `real` — её тикер в записи.
fn list(core: &Core, venue: &str, real: &str, ticker: &str) {
    let mut rows = networks()[&v(venue)].to_vec();
    rows.retain(|i| [real, "USDT"].contains(&i.asset.ticker.as_str()));
    rows.iter_mut().filter(|i| i.asset.ticker == real).for_each(|i| i.asset.ticker = ticker.into());
    core.inner.networks.write().unwrap().insert(v(venue), Arc::new(rows));
    pairs(core, venue, vec![(ticker, Cash::Base)]);
}

/// Стенд: ядро, монета и биржа, где её зовут не так, как в ядре.
struct Bench {
    core: Core,
    coin: Asset,
    off: VenueId,
    /// Тикер монеты на `off`.
    ticker: &'static str,
}

async fn bench(name: &str) -> Bench {
    let core = core(name).await;
    for (venue, ticker) in NAMES {
        list(&core, venue, "RWA", ticker);
    }
    rebuild(&core).await;
    let book = core.inner.coins.read().unwrap().clone();
    let coin = book.live.iter().find(|c| c.presence.len() == 2).expect("монета двух бирж").asset.clone();
    let (off, ticker) = NAMES.into_iter().find(|(_, t)| *t != coin.ticker).unwrap();
    Bench { core, coin, off: v(off), ticker }
}

impl Bench {
    fn other(&self) -> VenueId {
        v(NAMES.iter().find(|(x, _)| *x != self.off.0).unwrap().0)
    }

    /// Сделка: куплено на второй бирже, монеты на `off`.
    fn deal(&self) -> Deal {
        let dir = Direction { asset: self.coin.clone(), buy_on: self.other(), sell_on: self.off.clone(), buy_cash: Cash::Base, sell_cash: Cash::Base };
        let mut x = Deal::new("s1".into(), dir, Value::Null, Decimal::ONE);
        (x.at, x.qty, x.step) = (self.off.clone(), Decimal::TEN, Step::Halted);
        x
    }

    /// Сделка — в памяти ядра и в учёте.
    async fn keep(&self, x: &Deal) {
        self.core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
        unsettled::track(&self.core, x);
        persist::save_deal(&self.core.inner.deps.db, x).await.unwrap();
    }

    async fn enable(&self, on: bool) {
        enable(&self.core, &self.off, on).await;
    }

    /// «Перезапуск»: новое ядро на той же базе; справочник сетей — только второй биржи. Площадок в реестре шлюза нет, виды ставятся вручную.
    async fn restart(&self) -> Core {
        let core = self.started().await;
        assert!(core.inner.deals.lock().unwrap().contains_key("s1"), "сделка загружена");
        core
    }

    async fn started(&self) -> Core {
        self.core.inner.deps.db.ledger().write(|_| Ok(())).await.unwrap();
        let core = Core::start(self.core.inner.deps.clone()).await;
        *core.inner.kinds.write().unwrap() = kinds();
        let (venue, ticker) = NAMES.into_iter().find(|(x, _)| *x != self.off.0).unwrap();
        list(&core, venue, "RWA", ticker);
        core
    }

    fn on(&self, core: &Core) -> String {
        venue_ticker::on_venue(core, &self.coin, &self.off).ticker
    }
}

async fn enable(core: &Core, venue: &VenueId, on: bool) {
    core.inner.deps.settings.set("venue.enabled", Scope::Venue(venue.0.clone()), Some(json!(on)), "тест").await.unwrap();
    rebuild(core).await;
}

/// Записи учёта с тикерами: имена по порядку.
async fn saved(core: &Core) -> Vec<String> {
    core.inner.deps.db.ledger().write(|_| Ok(())).await.unwrap();
    let all = persist::load::<Value>(&core.inner.deps.db, "deal_tickers").await.unwrap();
    all.iter().flat_map(|x| x.as_array().unwrap()).map(|x| x["ticker"].as_str().unwrap().to_string()).collect()
}

async fn warned(core: &Core) -> Vec<String> {
    core.inner.deps.journal.flushed().await;
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.into_iter().filter(|e| e.kind == "core.deal_ticker").map(|e| e.message).collect()
}

#[tokio::test]
async fn switch_off_keeps_ticker_until_deal_ends() {
    let b = bench("o5-off").await;
    let core = &b.core;
    assert_eq!(b.on(core), b.ticker);
    let mut x = b.deal();
    b.keep(&x).await;
    b.enable(false).await;
    assert_eq!(b.on(core), b.ticker);
    assert_eq!(venue_ticker::asset_by_venue_ticker(core, &b.off, b.ticker), Some(b.coin.clone()), "событие биржи находит монету");
    let ((want, _), held) = feed_hold::want_disabled(core, &b.off);
    assert!(held && want.iter().map(|p| p.to_string()).collect::<Vec<_>>() == [b.ticker], "{want:?}");
    let book = arb::core::ask::own_book(&core.inner.market.read().unwrap(), &b.off, &b.on(core), &Cash::Base).is_some();
    assert!(book, "стакан продажи находится");
    assert!(warned(core).await.is_empty());
    // Сделка кончилась — тикер отпущен, запись убрана.
    (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
    b.keep(&x).await;
    b.enable(true).await;
    b.enable(false).await;
    assert_eq!(venue_ticker::asset_by_venue_ticker(core, &b.off, b.ticker), None);
    assert!(saved(core).await.is_empty());
}

#[tokio::test]
async fn restart_with_exchange_off_knows_ticker() {
    let b = bench("o5-restart-off").await;
    b.keep(&b.deal()).await;
    b.enable(false).await;
    let core = b.restart().await;
    assert_eq!(b.on(&core), b.ticker, "до первой пересборки");
    rebuild(&core).await;
    assert_eq!(b.on(&core), b.ticker, "после");
    assert!(warned(&core).await.is_empty());
}

#[tokio::test]
async fn restart_before_listing_comes_knows_ticker_and_listing_wins() {
    let b = bench("o5-restart-on").await;
    b.keep(&b.deal()).await;
    rebuild(&b.core).await;
    assert!(saved(&b.core).await.contains(&b.ticker.to_string()));
    let core = b.restart().await;
    rebuild(&core).await;
    assert_eq!(b.on(&core), b.ticker, "справочник сетей биржи ещё не пришёл");
    // Пришёл, а монета за это время переименована.
    list(&core, &b.off.0, "RWA", "NMT2");
    rebuild(&core).await;
    assert_eq!(b.on(&core), "NMT2");
    assert!(saved(&core).await.contains(&"NMT2".to_string()) && !saved(&core).await.contains(&b.ticker.to_string()));
    assert!(warned(&core).await.is_empty());
}

/// Сохранённый тикер на бирже теперь носит другая монета той же сети — не берётся: показное имя и одно предупреждение.
#[tokio::test]
async fn ticker_taken_by_other_coin_is_not_used() {
    let b = bench("o5-taken").await;
    b.keep(&b.deal()).await;
    rebuild(&b.core).await;
    let core = b.restart().await;
    list(&core, &b.off.0, "CAKE", b.ticker);
    rebuild(&core).await;
    assert_eq!(b.on(&core), b.coin.ticker);
    let now = venue_ticker::asset_by_venue_ticker(&core, &b.off, b.ticker).unwrap();
    assert_ne!(now, b.coin, "под этим тикером — другая монета");
    core.request_rebuild();
    rebuild(&core).await;
    let told = warned(&core).await;
    assert!(told.len() == 1 && told[0].contains("теперь у другой монеты"), "{told:?}");
}

/// Сделка начата до этой сборки: тикера в учёте нет — имя ядра, как раньше, и одно предупреждение.
#[tokio::test]
async fn deal_of_old_build_keeps_shown_name_and_warns_once() {
    let b = bench("o5-old").await;
    b.enable(false).await;
    persist::save_deal(&b.core.inner.deps.db, &b.deal()).await.unwrap();
    let core = b.restart().await;
    for _ in 0..3 {
        rebuild(&core).await;
    }
    assert_eq!(b.on(&core), b.coin.ticker);
    let told = warned(&core).await;
    assert!(told.len() == 1 && told[0].contains("неизвестен"), "{told:?}");
}

#[tokio::test]
async fn no_deals_no_records() {
    let b = bench("o5-none").await;
    b.enable(false).await;
    b.enable(true).await;
    assert!(saved(&b.core).await.is_empty() && warned(&b.core).await.is_empty());
}

/// М2: сети включённой биржи ещё не пришли — тикер не «неизвестен»: ждём молча. Пришли, а монеты в них нет — одно предупреждение; вернулась и
/// пропала снова — ещё одно.
#[tokio::test]
async fn no_warning_until_networks_come() {
    let b = bench("o5-wait").await;
    persist::save_deal(&b.core.inner.deps.db, &b.deal()).await.unwrap();
    let core = b.restart().await;
    for _ in 0..2 {
        rebuild(&core).await;
    }
    assert!(warned(&core).await.is_empty(), "справочник ещё в пути");
    list(&core, &b.off.0, "CAKE", "CAKE");
    for _ in 0..2 {
        rebuild(&core).await;
    }
    assert_eq!(warned(&core).await.len(), 1);
    list(&core, &b.off.0, "RWA", b.ticker);
    rebuild(&core).await;
    assert_eq!(b.on(&core), b.ticker);
    assert_eq!(warned(&core).await.len(), 1);
}

/// Делает запись учёта нечитаемой: тело — не текст.
async fn spoil(core: &Core, kind: &'static str, id: &'static str) {
    let sql = "INSERT INTO core_state (kind, id, body, updated_at) VALUES (?1, ?2, X'00FF', '') ON CONFLICT(kind, id) DO UPDATE SET body = X'00FF'";
    core.inner.deps.db.ledger().write(move |c| c.execute(sql, [kind, id]).map(|_| ())).await.unwrap();
}

/// Есть ли у записи тикеров прежнее нечитаемое тело (None — записи нет).
async fn body(core: &Core) -> Option<String> {
    core.inner.deps.db.ledger().write(|_| Ok(())).await.unwrap();
    let sql = "SELECT hex(body) FROM core_state WHERE kind = 'deal_tickers'";
    let all: Vec<String> = core.inner.deps.db.ledger().read(move |c| c.prepare(sql)?.query_map([], |r| r.get(0))?.collect()).await.unwrap();
    all.into_iter().next()
}

/// М3: тикеры или сделки при запуске не прочитаны — запись остаётся как есть до следующего запуска.
#[tokio::test]
async fn unread_records_are_not_overwritten() {
    let b = bench("o5-unread").await;
    b.keep(&b.deal()).await;
    rebuild(&b.core).await;
    let kept = body(&b.core).await.expect("тикеры записаны");
    // Сделки не читаются — для ядра их нет: набор пуст, но запись не убирается.
    spoil(&b.core, "deal", "broken").await;
    let core = b.started().await;
    assert!(core.inner.deals.lock().unwrap().is_empty());
    rebuild(&core).await;
    assert_eq!(body(&core).await.as_ref(), Some(&kept));
    b.core.inner.deps.db.ledger().write(|c| c.execute("DELETE FROM core_state WHERE id = 'broken'", []).map(|_| ())).await.unwrap();
    // Не читаются сами тикеры: сделка есть, а запись не перезаписывается неполным набором.
    spoil(&b.core, "deal_tickers", "deal_tickers").await;
    let core = b.restart().await;
    rebuild(&core).await;
    assert_eq!(body(&core).await.as_deref(), Some("00FF"));
}

/// М4: «Беру на себя» — тикер помнится до закрытия: «Вернуть боту» при выключенной бирже найдёт его. Закрыли — отпущен.
#[tokio::test]
async fn coins_of_human_keep_ticker_until_closed() {
    let b = bench("o5-human").await;
    let core = &b.core;
    let mut x = b.deal();
    x.step = Step::TakenOver;
    b.keep(&x).await;
    let h = ManualHolding { id: "h1".into(), deal_id: x.id.clone(), venue: b.off.clone(), asset: b.coin.clone(), qty: x.qty, reason: "тест".into(), taken_at: chrono::Utc::now() };
    core.inner.holdings.lock().unwrap().insert(h.id.clone(), (h, x.clone()));
    b.enable(false).await;
    assert_eq!(b.on(core), b.ticker);
    assert!(saved(core).await.contains(&b.ticker.to_string()) && warned(core).await.is_empty());
    core.inner.holdings.lock().unwrap().clear();
    b.enable(true).await;
    b.enable(false).await;
    assert!(saved(core).await.is_empty() && b.on(core) == b.coin.ticker);
}

/// Факт покупки сделки.
fn bought(x: &Deal) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: x.direction.buy_on.clone(),
            asset: x.direction.asset.clone(),
            side: Side::Buy,
            qty: Decimal::TEN,
            worst_price: OwnPx::for_test(Decimal::ONE),
            deal_id: x.id.clone(),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: Decimal::TEN,
        avg_price: Decimal::ONE,
        fees: vec![],
        venue_ref: "составлено".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    }
}

/// М5: остановленная сделка без монет тикер не держит. Иначе, когда биржа оставила под этим тикером монету другой сети, баланс без сети
/// подходил бы двум монетам и остался бы без адреса.
#[tokio::test]
async fn halted_deal_without_coins_holds_nothing() {
    let b = bench("o5-empty").await;
    let core = &b.core;
    let mut x = b.deal();
    // Куплено и продано без остатка: покупка с ответом биржи у сделки есть.
    (x.qty, x.buy) = (Decimal::ZERO, Some(bought(&x)));
    b.keep(&x).await;
    b.enable(false).await;
    assert_eq!(venue_ticker::asset_by_venue_ticker(core, &b.off, b.ticker), None);
    assert!(saved(core).await.is_empty() && warned(core).await.is_empty());
    // Исход продажи не выяснен — монеты могли остаться: тикер нужен, чтобы спросить.
    b.enable(true).await;
    x.sale_unsure = true;
    b.keep(&x).await;
    b.enable(false).await;
    assert_eq!(b.on(core), b.ticker);
}

/// Критик правок О4/О5, М1: биржа не ответила на покупку — сделка остановлена без монет и без факта покупки (executor.rs `unknown`), но монеты
/// могли прийти: тикер нужен, чтобы их найти.
#[tokio::test]
async fn halted_buy_without_answer_keeps_ticker() {
    let b = bench("o5-buy").await;
    let core = &b.core;
    let mut x = b.deal();
    (x.qty, x.buy) = (Decimal::ZERO, None);
    b.keep(&x).await;
    b.enable(false).await;
    assert_eq!(b.on(core), b.ticker);
    assert!(warned(core).await.is_empty());
}
