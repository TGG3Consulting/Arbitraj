//! Файл: tests/return_dex_681_common/mod.rs
//! Что делает: проверка механизма, не запись — стенд решения 681 для случая ATS: монеты лежат на кошельке DEX, сделка
//! возвращается на биржу MEXC, откуда приехала, а счёт биржи не чист (locked). Живое ядро — стенд tests/deod_661_common;
//! поверх его площадок (road.rs) — вывод, зачисление, баланс с locked и стоимость вывода. Цены и балансы задаёт тест, ответы
//! составлены по контракту шлюза.
//! Кто вызывает: tests/return_dex_681.rs, tests/return_foreign_681.rs. От чего зависит: arb::core, tests/deod_661_common.

mod road;

use std::sync::{Arc, Mutex};

use arb::core::deal::Deal;
use arb::core::types::*;
use arb::gateway::contract::VenueKind;
use arb::gateway::events::MarketEvent;
use rust_decimal::Decimal;
use serde_json::json;

use crate::deod_661_common::shop::{Shop, State};
use crate::deod_661_common::*;

pub use road::{Road, Way};

/// Сделка, счёт и монета у всех тестов набора одни, а замок счёта и карта перегонов — общие на процесс: тесты идут по одному.
static ONE: Mutex<()> = Mutex::new(());

/// Тело теста на большом стеке, по одному в процессе.
pub fn alone<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let _turn = ONE.lock().unwrap_or_else(|p| p.into_inner());
    big(body);
}

/// Стенд, счёт MEXC и путь между ним и кошельком DEX.
pub struct Home {
    pub s: Stand,
    pub mexc: Shop,
    pub way: Arc<Way>,
}

/// На DEX — `coin` монет; цены DEX и MEXC — одним уровнем; на MEXC locked = 1. Ожидание чистого счёта — секунда.
/// `relays` — предел перегонов: после запуска настройки не менять — смена будит пересборку справочника.
pub async fn home(name: &str, coin: &str, dex: &str, mexc: &str, relays: u32) -> Home {
    let s = stand(&format!("681-{name}"), level("0.0001", "1")).await;
    let shop = Shop(Arc::new(State {
        id: "mexc",
        kind: VenueKind::Cex,
        bids: Mutex::new(level(mexc, "1000000")),
        after_order: Default::default(),
        after_quote: Default::default(),
        replies: Default::default(),
        orders: Default::default(),
        quotes: Default::default(),
        cur: Mutex::new("USDT"),
        coin: Default::default(),
        coin_after: Default::default(),
        withdrawals: Default::default(),
        deep: Default::default(),
    }));
    *s.dex.0.bids.lock().unwrap() = level(dex, "1000000");
    *s.dex.0.coin.lock().unwrap() = d(coin);
    let way = Arc::new(Way { locked: Mutex::new(Decimal::ONE), reads: Mutex::new(vec![0]), ..Default::default() });
    for (shop, peer) in [(&shop, &s.dex), (&s.dex, &shop)] {
        let road = Road { shop: shop.clone(), peer: peer.clone(), way: way.clone() };
        s.core.inner.deps.gw.register(Arc::new(road)).await;
    }
    s.core.inner.kinds.write().unwrap().push((v("mexc"), VenueKind::Cex));
    for (key, val) in [("venue.quote_asset", json!("USDT")), ("venue.enabled", json!(true)), ("venue.book_stale_ms", json!(5000)),
        ("venue.networks_stale_s", json!(3600)), ("transfer.max_time_s", json!(1))] {
        s.set(key, Some("mexc"), val).await;
    }
    s.set("stuck.max_relays", None, json!(relays)).await;
    s.set("profit.sigma_window_min", None, json!(60)).await;
    s.set("profit.price_move_k", None, json!("1")).await;
    for (from, to) in [("bsc_dex", "mexc"), ("mexc", "bsc_dex")] {
        s.set("venue.status_poll_ms", Some(from), json!(10)).await;
        s.set("profit.transit_mode", Some(from), json!("manual")).await;
        s.set("profit.transit_manual_s", Some(from), json!(16)).await;
        calm(&s, from, to);
    }
    let ev = MarketEvent::SpotPairs { venue: v("mexc"), tickers: vec![COIN.into()], pairs: vec![pair(None)], loaded_at: chrono::Utc::now(), cut: vec![] };
    s.core.inner.market.write().unwrap().apply(ev);
    // Новые настройки площадки будят фоновую пересборку справочника (rebuild.rs), она стирает справочник стенда: ставим его,
    // когда пересборка отработала.
    let mut quiet = 0;
    while quiet < 3 {
        let kept = s.core.inner.coins.read().unwrap().live.iter().any(|c| c.at(&v("mexc")).is_some());
        quiet = if kept { quiet + 1 } else { 0 };
        if !kept {
            s.coins(true, &["mexc", "bsc_dex"]);
            let net = s.core.inner.coins.read().unwrap().live[0].presence[0].info.clone().unwrap();
            s.core.inner.networks.write().unwrap().insert(v("mexc"), Arc::new(vec![net]));
        }
        s.units_known();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Home { s, mexc: shop, way }
}

/// σ продажи на `to` монет с `from` — ряд цен составлен тестом, как Stand::sigma.
fn calm(s: &Stand, from: &str, to: &str) {
    let now = chrono::Utc::now();
    let mut vol = s.core.inner.vol.lock().unwrap();
    for i in 0..60 {
        let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
        let t = now - chrono::Duration::seconds(600 - i * 10);
        vol.sample(&v(to), &asset(), &arb::core::types::Cash::Base, Side::Sell, &v(from), p, t, Some(60));
    }
}

/// Режим застрявшей монеты до конца; журнал перегона — в вывод теста (виден при падении). Возвращает: хронологию.
pub async fn relay(h: &Home) -> Vec<String> {
    let t = run(&h.s, arrived()).await;
    for r in h.s.core.inner.deps.journal.list(1000, None).await.unwrap().iter().rev() {
        println!("{} {}", r.kind, r.message);
    }
    t
}

/// Сделка, купленная на MEXC и зачисленная на DEX: LEFT монет, вложено 265 (с затратами 283) — в минусе на обеих площадках.
fn arrived() -> Deal {
    let mut x = deal(REST, LEFT, "265");
    x.direction = Direction { asset: asset(), buy_on: v("mexc"), sell_on: v("bsc_dex"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    x.at = v("bsc_dex");
    let leg = |venue: &str, status| Transfer {
        venue: v(venue),
        asset: asset(),
        network: "BEP20".into(),
        amount: d(LEFT),
        status,
        venue_ref: if venue == "mexc" { "681-w" } else { "" }.into(),
        tx_hash: Some("681-tx".into()),
        fee: None,
        updated_at: chrono::Utc::now(),
    };
    x.transfers = vec![leg("mexc", TransferStatus::Sent), leg("bsc_dex", TransferStatus::Credited)];
    x
}
