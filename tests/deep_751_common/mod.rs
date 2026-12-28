//! Файл: tests/deep_751_common/mod.rs
//! Что делает: стенд решения 751 — живое ядро (SQLite во временной папке) и настоящий адаптер XT.com, который ходит по
//! HTTP в локальный сервер. Сервер читает `limit` запроса стакана, отдаёт столько строк и записывает каждый limit.
//! Уровни — запись WKC на MEXC 28.12.2026 (tests/data/wkc_mexc_2026-12-28). СОСТАВЛЕНО ПО ФОРМАТУ документации XT: ответ на
//! ордер (исполнение считается по этому же стакану: IOC, уровни не хуже цены заявки), баланс, правила пары wkc_usdt (из
//! живой записи pepe_usdt, шаг цены мельче). У XT самый полный стакан — 500 строк, у MEXC — больше: порядок тот же.
//! Стакана потока у стенда нет — первым всегда идёт обычный снимок REST на venue.depth_levels = 20 строк (как у MEXC).
//! Кто вызывает: tests/deep_book_751.rs, tests/deep_order_751.rs.
//! От чего зависит: arb::core, arb::venues::xt, arb::settings, arb::storage, arb::gateway, arb::secrets.
#![allow(dead_code)]

mod server;

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::deps::Deps;
use arb::core::types::*;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use arb::venues::xt::{pairs::Snapshot, symbols::Symbols, symbols_parse};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

pub use server::Srv;

/// Количество и вложенное сделки стенда (круглые числа, README записи).
pub const Q: &str = "28580000000";
pub const INVESTED: &str = "1430";
const STACK: usize = 16 * 1024 * 1024;

pub struct Stand {
    pub core: Core,
    pub settings: Store,
    pub srv: Srv,
}

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

pub fn xt() -> VenueId {
    VenueId("xt".into())
}

pub fn wkc() -> Asset {
    Asset { ticker: "WKC".into(), chain: None, contract: None }
}

/// Уровни покупателей записи: (цена, количество) строками, от лучшей цены.
pub fn bids() -> Vec<(String, String)> {
    use std::io::Read;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/wkc_mexc_2026-12-28/book.json.gz");
    let mut text = String::new();
    let file = std::fs::File::open(path).unwrap();
    flate2::read::GzDecoder::new(file).read_to_string(&mut text).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    serde_json::from_value(v["bids"].clone()).unwrap()
}

/// Тело теста в потоке со стеком STACK на своём рантайме; дольше 60 с — ошибка (круг продажи обязан кончаться).
pub fn big<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let run = move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(60), body).await })
            .expect("продажа не закончилась");
    };
    std::thread::Builder::new().stack_size(STACK).spawn(run).unwrap().join().unwrap();
}

/// Стенд со стаканом `book`; режим застрявшей монеты — «Перегон», порог 20 % (как у владельца 28.12).
pub async fn stand(name: &str, book: Vec<(String, String)>) -> Stand {
    let p = std::env::temp_dir().join(format!("arb-751-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    let db = Db::open(&p.join("t.sqlite")).unwrap();
    let (changes, _) = tokio::sync::broadcast::channel(64);
    let (jtx, _) = tokio::sync::broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let (url, srv) = server::serve(book).await;
    let vault = arb::secrets::Vault::locked(p.join("secrets.enc"));
    let kdf = arb::secrets::crypto::KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
    let pw = || Zeroizing::new("тест".to_string());
    vault.create(pw(), kdf).await.unwrap();
    for n in ["xt.api_key", "xt.api_secret"] {
        vault.change(pw(), n, Some(Zeroizing::new("k".to_string())), kdf).await.unwrap();
    }
    for (n, v) in [
        ("http.timeout_ms", json!(5000)),
        ("http.body_idle_ms", json!(5000)),
        ("http.total_ms", json!(10000)),
        ("http.max_body_bytes", json!(10_000_000)),
        ("stuck.mode", json!("relay")),
        ("stuck.max_relays", json!(1)),
        ("stuck.relay_max_loss_pct", json!("20")),
    ] {
        settings.set(n, Scope::Global, Some(v), "тест").await.unwrap();
    }
    for (n, v) in [
        ("venue.rest_url", json!(url)),
        ("venue.enabled", json!(true)),
        ("venue.quote_asset", json!("USDT")),
        ("venue.symbols_refresh_s", json!(3600)),
        ("feed.stale_after_ms", json!(30000)),
        ("venue.book_stale_ms", json!(5000)),
        ("venue.book_stream", json!("depth")),
        ("venue.depth_levels", json!(20)),
        ("venue.ws_url", json!("wss://stream.xt.com/public")),
        ("venue.ws_ping_ms", json!(20000)),
        ("venue.ws_silence_ms", json!(30000)),
        ("venue.ws_subs_per_sec", json!(10)),
        ("venue.ws_streams_per_msg", json!(10)),
        ("venue.ws_reconnect_pause_ms", json!(1000)),
        ("venue.order_time_in_force", json!("IOC")),
        ("venue.order_poll_ms", json!(10)),
        ("venue.order_final_wait_ms", json!(50)),
        ("venue.recv_window_ms", json!(5000)),
        ("exec.rest_book_retry_ms", json!(60000)),
    ] {
        settings.set(n, Scope::Venue("xt".into()), Some(v), "тест").await.unwrap();
    }
    let ctx = arb::venues::xt::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: reqwest::Client::new(),
        journal: journal.clone(),
        raw: RawLog::start(p.join("raw"), settings.clone()),
    };
    let gw = Registry::new();
    gw.register(Arc::new(arb::venues::xt::Xt::new(ctx))).await;
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault,
        journal: journal.clone(),
    };
    let deps = Deps { gw, settings: settings.clone(), journal, notifier, db, changes, buffer: 64, data_dir: p };
    let core = Core::start(deps).await;
    // Правила пары — тем же разбором, что у адаптера: без них части «здесь» нет (решение 528).
    let parsed = symbols_parse::parse_list(&server::pair_list(), "USDT").unwrap();
    let symbols = Symbols::default();
    let now = chrono::Utc::now();
    symbols.load(parsed.map.unwrap(), now);
    let event = Snapshot::build(&symbols, &[wkc()], Some("IOC")).event(xt(), now);
    core.inner.market.write().unwrap().apply(event);
    Stand { core, settings, srv }
}

impl Stand {
    pub async fn set(&self, name: &str, v: Value) {
        self.settings.set(name, Scope::Global, Some(v), "тест").await.unwrap();
    }

    pub async fn set_xt(&self, name: &str, v: Value) {
        self.settings.set(name, Scope::Venue("xt".into()), Some(v), "тест").await.unwrap();
    }

    pub fn saved(&self, id: &str) -> Deal {
        self.core.deals().into_iter().find(|x| x.id == id).unwrap()
    }

    pub fn lines(&self, id: &str) -> Vec<String> {
        self.saved(id).timeline.into_iter().map(|x| x.1).collect()
    }

    /// Котировка продажи `qty` монет (trade_ops::sell_value).
    pub async fn value(&self, qty: &str) -> Result<(Decimal, Quote), String> {
        arb::core::trade_ops::sell_value(&self.core, None, &xt(), &wkc(), d(qty)).await
    }

    /// Режим застрявшей монеты для сделки.
    pub async fn stuck(&self, x: Deal) {
        use arb::core::stuck_reason::StuckReason;
        arb::core::ledger::save(&self.core, &x).await;
        arb::core::stuck::handle_as_is(&self.core, x, StuckReason::Unprofitable).await;
    }
}

/// Запись покупки сделки: с ней порог остатка после частичной продажи считается от его себестоимости (решение 661).
pub fn bought(mut x: Deal) -> Deal {
    let avg = x.invested / x.qty;
    x.buy = Some(TradeResult {
        request: TradeRequest {
            venue: x.direction.buy_on.clone(),
            asset: wkc(),
            side: Side::Buy,
            qty: x.qty,
            worst_price: avg,
            deal_id: x.id.clone(),
            route: None,
            exit_position: false,
            remeasure: None,
        },
        status: TradeStatus::Filled,
        filled_qty: x.qty,
        avg_price: avg,
        fees: vec![],
        venue_ref: "стенд".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    });
    x
}

/// Сделка bsc_dex → xt: `qty` монет лежат на xt, вложено `invested`.
pub fn deal(id: &str, qty: &str, invested: &str) -> Deal {
    let dir = Direction { asset: wkc(), buy_on: VenueId("bsc_dex".into()), sell_on: xt() };
    let mut x = Deal::new(id.into(), dir, json!(null), Decimal::ZERO);
    x.at = xt();
    x.qty = d(qty);
    x.invested = d(invested);
    x.step = Step::Selling;
    x
}
