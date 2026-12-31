//! Файл: tests/core_tails_622.rs
//! Что проверяет: решение 622 (К30) на ядре без площадок с настоящей SQLite во временной папке:
//! - метка пробы «[проба 526: …]» доходит от ошибки адаптера до StuckAlert.error через core/sell_unsent.rs (продажа
//!   ботом) и core/manual_sell.rs (кнопка) — раньше проверялись только функции (tests/minout_probe_526.rs). Текст отказа —
//!   из журнала бота, BILL 14.12 (сделка 20261214223348961BILL), R — sim_out её сухой продажи;
//! - «нет цены»: нет стакана и не задана настройка — свои виды, а не Other; текст для человека прежний.
//!
//! Кто вызывает: cargo test. Моков нет.

use std::str::FromStr;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::deps::Deps;
use arb::core::no_price::{NoPriceKind, OwnKind};
use arb::core::op_error::OpError;
use arb::core::sell_unsent::Retry;
use arb::core::types::{Asset, Direction, StuckAlert, VenueId};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::registry::Registry;
use arb::gateway::sell_probe::SellProbe;
use arb::notify::dispatch::Notifier;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::venues::bsc_dex::exec::executor::remeasure_bare::{fact, tag};
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::broadcast;

/// Текст отказа из журнала бота (как в tests/minout_probe_526.rs).
const BILL: &str = "проба исполнителя откатилась — код 3: execution reverted: 0x; доля 1: minOut 25.444656837740628141 USDT, ожидалось 25.572519 USDT, модельный налог монеты 0%; доля 2: minOut 25.402107001458856081 USDT, ожидалось 25.529756 USDT, модельный налог монеты 0%";

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

async fn start(name: &str) -> Core {
    let dir = std::env::temp_dir().join(format!("arb-622-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        journal: journal.clone(),
    };
    let gw = Registry::new();
    Core::start(Deps { gw, settings, journal, notifier, db, changes, buffer: 64, data_dir: dir }).await
}

fn bill() -> Direction {
    let v = |id: &str| VenueId(id.into());
    let asset = Asset { chain: None, ticker: "BILL".into(), contract: None };
    Direction { asset, buy_on: v("mexc"), sell_on: v("bsc_dex"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base }
}

fn deal(id: &str) -> Deal {
    let mut x = Deal::new(id.into(), bill(), json!(null), Decimal::ZERO);
    x.at = x.direction.sell_on.clone();
    (x.qty, x.invested, x.step) = (Decimal::from(1000), Decimal::from(50), Step::Selling);
    x
}

fn alert_of(core: &Core, id: &str) -> StuckAlert {
    let alerts = arb::core::engine::lk(&core.inner.alerts);
    alerts.values().find(|(a, _)| a.deal_id == id).map(|(a, _)| a.clone()).expect("алерта нет")
}

#[tokio::test]
async fn probe_mark_reaches_the_alert_by_both_ways() {
    let core = start("mark").await;
    let exp = [(d("25.572519"), Decimal::ZERO), (d("25.529756"), Decimal::ZERO)];
    let p = fact(true, Some(d("49.4755")), &exp, "USDT", (73_000_000, 1_765_750_428));
    let at = Some(VenueId("bsc_dex".into()));
    let e = OpError::from(&tag(GatewayError::new(ErrorCode::NoRoute, at, BILL), &p, &exp));
    arb::core::sell_unsent::alert(&core, deal("622A"), &e, &Retry::No).await;
    arb::core::manual_sell::gas(&core, deal("622B"), &e).await;
    for id in ["622A", "622B"] {
        let text = alert_of(&core, id).error.expect("текст отказа");
        assert!(text.contains("[проба 526:"), "{id}: {text}");
        assert_eq!(SellProbe::parse(&text), Some(p.clone()), "{id}");
    }
}

#[tokio::test]
async fn no_price_reasons_have_their_own_kinds() {
    let core = start("kinds").await;
    let e = arb::core::prices::for_direction(&core, &bill(), None).await.unwrap_err();
    assert_eq!(e.kind, NoPriceKind::Own(OwnKind::NoRefPrice));
    assert_eq!(e.text, "нет опорной цены: стакан монеты не пришёл ни с одной биржи");
    let e = arb::core::prices::for_direction(&core, &bill(), Some(Decimal::ONE)).await.unwrap_err();
    assert_eq!(e.kind, NoPriceKind::Gateway(ErrorCode::NotConfigured), "{e}");
    assert_eq!(e.venue, Some(VenueId("mexc".into())));
    assert!(e.text.contains("money.max_per_trade_usd"), "{e}");
}
