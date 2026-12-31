//! Файл: tests/deod_661_common/start.rs
//! Что делает: запуск стенда решения 661 — ядро на SQLite во временной папке, три площадки, настройки «Перегона».
//! Кто вызывает: tests/sell_split_*_661.rs.
use std::sync::{Arc, Mutex};

use arb::core::Core;
use arb::core::deps::Deps;
use arb::core::types::*;
use arb::gateway::contract::VenueKind;
use arb::gateway::events::MarketEvent;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::store::Store;
use arb::storage::{db::Db, journal::Journal};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use super::shop::{Bids, Shop, State};
use super::{Q, Stand, asset, d, level, v};

fn shop(id: &'static str, kind: VenueKind, bids: Bids, coin: &str) -> Shop {
    Shop(Arc::new(State {
        id,
        kind,
        bids: Mutex::new(bids),
        after_order: Default::default(),
        after_quote: Default::default(),
        replies: Default::default(),
        orders: Default::default(),
        quotes: Default::default(),
        cur: Mutex::new("USDT"),
        coin: Mutex::new(d(coin)),
        coin_after: Default::default(),
        withdrawals: Default::default(),
        deep: Default::default(),
    }))
}

/// Стенд: на bingx — стакан `bids` и всё количество сделки; bsc_dex и poloniex — по одной цене.
pub async fn stand(name: &str, bids: Bids) -> Stand {
    let p = std::env::temp_dir().join(format!("arb-661-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    open(p, bids).await
}

/// Новое ядро на базе стенда `name` — перезапуск бота.
pub async fn restarted(name: &str, bids: Bids) -> Stand {
    let p = std::env::temp_dir().join(format!("arb-661-{name}-{}", std::process::id()));
    open(p, bids).await
}

/// Ядро, площадки и настройки в папке `p`.
async fn open(p: std::path::PathBuf, bids: Bids) -> Stand {
    let db = Db::open(&p.join("t.sqlite")).unwrap();
    let (changes, _) = tokio::sync::broadcast::channel(64);
    let (jtx, _) = tokio::sync::broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(p.join("secrets.enc")),
        journal: journal.clone(),
    };
    let gw = Registry::new();
    let core = Core::start(Deps {
        gw: gw.clone(),
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: p,
    })
    .await;
    let s = Stand {
        core,
        bingx: shop("bingx", VenueKind::Cex, bids, Q),
        polo: shop("poloniex", VenueKind::Cex, level("0.0001", "1000000"), "0"),
        dex: shop("bsc_dex", VenueKind::Dex, level("0.0078", "1000000"), "0"),
    };
    let mut kinds = vec![];
    for x in [&s.bingx, &s.polo, &s.dex] {
        kinds.push((v(x.0.id), x.0.kind));
        gw.register(Arc::new(x.clone())).await;
        s.set("venue.quote_asset", Some(x.0.id), json!("USDT")).await;
        s.set("venue.enabled", Some(x.0.id), json!(true)).await;
    }
    *s.core.inner.kinds.write().unwrap() = kinds;
    for x in ["bingx", "poloniex"] {
        s.set("venue.book_stale_ms", Some(x), json!(5000)).await;
        s.set("venue.networks_stale_s", Some(x), json!(3600)).await;
    }
    s.set("dex.chain", Some("bsc_dex"), json!("bsc")).await;
    s.set("exec.dex_slippage_pct", Some("bsc_dex"), json!("1")).await;
    s.set("stuck.mode", None, json!("relay")).await;
    s.set("stuck.max_relays", None, json!(1)).await;
    s.set("stuck.relay_max_loss_pct", None, json!("20")).await;
    s.set("stuck.unsent_retries_max", None, json!(2)).await;
    s.set("sell.market_on_price_range", None, json!(true)).await;
    s.pairs(None);
    s.coins(true, &["bingx", "bsc_dex"]);
    let check = CoinCheck {
        venue: v("bsc_dex"),
        asset: asset(),
        taxes: CheckState::Known(TokenTaxes {
            buy_pct: Decimal::ZERO,
            sell_pct: Decimal::ZERO,
            transfer_pct: Decimal::ZERO,
        }),
        source: "стенд".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    };
    let ev = MarketEvent::CoinCheck(check);
    s.core.inner.market.write().unwrap().apply(ev);
    s
}
