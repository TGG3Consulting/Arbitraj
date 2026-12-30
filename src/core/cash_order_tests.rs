//! Проверки штатного входа IOC, общей денежной брони и холодной сверки старого клиентского ID.
use super::*;
use crate::core::cash_order_test_venue::Spot;
use crate::{
    core::{
        deps::Deps,
        types::{Asset, VenueId},
    },
    gateway::registry::Registry,
    notify::dispatch::Notifier,
    settings::{scope::Scope, store::Store},
    storage::{db::Db, journal::Journal, ledger_db::count_io},
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use tokio::sync::broadcast;
fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "arb-cash-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}
async fn start(p: &Path) -> Core {
    let db = Db::open(&p.join("test.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    settings
        .set(
            "venue.quote_asset",
            Scope::Venue("bingx".into()),
            Some(json!("USDT")),
            "test",
        )
        .await
        .unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: crate::secrets::Vault::locked(p.join("secrets.enc")),
        journal: journal.clone(),
    };
    Core::start(Deps {
        gw: Registry::new(),
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: p.to_owned(),
    })
    .await
}
fn buy(id: &str, cap: i64) -> TradeRequest {
    TradeRequest {
        venue: VenueId("bingx".into()),
        asset: Asset {
            chain: None,
            contract: None,
            ticker: "X".into(),
        },
        side: Side::Buy,
        qty: cap.into(),
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: id.into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    }
}
async fn mixed(core: &Core, spot: Arc<Spot>, req: TradeRequest) -> GatewayResult<TradeResult> {
    intent::scope(
        &core.inner.deps.db,
        "mixed-buy",
        intent::Request::Order(Box::new(req.clone())),
        order(core, spot, req, 1, true),
    )
    .await
}
#[tokio::test]
async fn ordinary_inactive_buy_has_zero_added_sql_and_balance_requests() {
    let p = dir();
    let core = start(&p).await;
    let spot = Arc::new(Spot::default());
    let (result, io) = count_io(order(&core, spot.clone(), buy("legacy", 80), 1, false)).await;
    result.unwrap();
    assert_eq!(io, (0, 0));
    assert_eq!(spot.reads.load(Ordering::SeqCst), 0);
    assert_eq!(spot.posts.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn mixed_unknown_then_ordinary_buy_and_cold_replay_use_the_same_account() {
    let p = dir();
    let spot = Arc::new(Spot::default());
    let req = buy("base", 60);
    {
        let core = start(&p).await;
        *spot.unknown.lock().unwrap() = true;
        assert_eq!(
            mixed(&core, spot.clone(), req.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::OutcomeUnknown
        );
        assert_eq!(
            order(&core, spot.clone(), buy("bsc", 80), 1, false)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InsufficientBalance
        );
    }
    let core = start(&p).await;
    assert_eq!(
        order(&core, spot.clone(), buy("bsc", 80), 1, false)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InsufficientBalance
    );
    *spot.account.lock().unwrap() = "changed".into();
    assert_eq!(
        mixed(&core, spot.clone(), req.clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::OutcomeUnknown
    );
    *spot.account.lock().unwrap() = "original-uid".into();
    *spot.unknown.lock().unwrap() = false;
    let fill = mixed(&core, spot.clone(), req).await.unwrap();
    assert_eq!(fill.filled_qty, 30.into());
    assert_eq!(spot.posts.load(Ordering::SeqCst), 1);
    assert_eq!(
        order(&core, spot.clone(), buy("bsc", 80), 1, false)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InsufficientBalance
    );
    let bucket = spot.bucket();
    *spot.balance.lock().unwrap() = 68.into();
    spot.witnessed.lock().unwrap().push(funds::Booked {
        bucket: bucket.clone(),
        order: fill.venue_ref.clone(),
        debit: 32.into(),
    });
    order(&core, spot.clone(), buy("bsc", 68), 1, false)
        .await
        .unwrap();
    assert_eq!(spot.posts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn ordinary_then_mixed_adopts_the_original_in_flight_order_without_a_second_post() {
    let p = dir();
    let core = start(&p).await;
    let enter = Arc::new(tokio::sync::Notify::new());
    let leave = Arc::new(tokio::sync::Notify::new());
    let venue = Arc::new(Spot {
        enter: Some(enter.clone()),
        leave: Some(leave.clone()),
        ..Spot::default()
    });
    *venue.unknown.lock().unwrap() = true;
    let regular = tokio::spawn({
        let c = core.clone();
        let v = venue.clone();
        async move { order(&c, v, buy("bsc", 80), 1, false).await }
    });
    enter.notified().await;
    let other = buy("base", 80);
    assert_eq!(
        mixed(&core, venue.clone(), other.clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::InsufficientBalance
    );
    leave.notify_one();
    assert_eq!(
        regular.await.unwrap().unwrap_err().code,
        ErrorCode::OutcomeUnknown
    );
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
    drop(core);
    let core = start(&p).await;
    assert_eq!(
        mixed(&core, venue.clone(), other).await.unwrap_err().code,
        ErrorCode::InsufficientBalance
    );
    *venue.unknown.lock().unwrap() = false;
    order(&core, venue.clone(), buy("bsc", 80), 1, false)
        .await
        .unwrap();
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn interrupted_before_receiving_the_native_id_preserves_only_the_saved_budget_on_restart() {
    use crate::core::{
        deal::{Deal, Step},
        types::Direction,
    };
    let p = dir();
    {
        let core = start(&p).await;
        let req = buy("ordinary", 80);
        let mut d = Deal::new(
            req.deal_id,
            Direction {
                asset: req.asset,
                buy_on: req.venue,
                sell_on: VenueId("dex".into()),
                buy_cash: crate::core::types::Cash::Base,
                sell_cash: crate::core::types::Cash::Base,
            },
            json!({"size":{"budget":"80"},"cash_buy_origin":{"owner":"signature-owner","currency":"USDT","cap":"80"}}),
            Decimal::ZERO,
        );
        d.step = Step::Halted;
        crate::core::persist::save_deal(&core.inner.deps.db, &d)
            .await
            .unwrap();
    }
    let core = start(&p).await;
    let venue = Arc::new(Spot::default());
    assert_eq!(
        mixed(&core, venue.clone(), buy("base", 21))
            .await
            .unwrap_err()
            .code,
        ErrorCode::InsufficientBalance
    );
    *venue.unknown.lock().unwrap() = true;
    assert_eq!(
        mixed(&core, venue.clone(), buy("base", 20))
            .await
            .unwrap_err()
            .code,
        ErrorCode::OutcomeUnknown
    );
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn terminal_ordinary_fill_before_first_mixed_is_saved_with_its_exact_debit_and_client_id() {
    use crate::core::{
        deal::{Deal, Step},
        types::Direction,
    };
    let p = dir();
    let venue = Arc::new(Spot::default());
    {
        let core = start(&p).await;
        let req = buy("ordinary-first", 80);
        let mut d = Deal::new(
            req.deal_id.clone(),
            Direction {
                asset: req.asset.clone(),
                buy_on: req.venue.clone(),
                sell_on: VenueId("dex".into()),
                buy_cash: crate::core::types::Cash::Base,
                sell_cash: crate::core::types::Cash::Base,
            },
            json!({}),
            Decimal::ZERO,
        );
        d.buy = Some(order(&core, venue.clone(), req, 1, false).await.unwrap());
        remember(&core, &mut d);
        crate::core::ledger::finish(&core, &mut d, Step::Closed, "синтетическая проверка").await;
        assert_eq!(
            d.plan["cash_legacy_ioc"][0]["lookup"]["client_id"],
            "client-ordinary-first"
        );
        crate::core::persist::save_deal(&core.inner.deps.db, &d)
            .await
            .unwrap();
        let (answer, io) =
            count_io(order(&core, venue.clone(), buy("unrelated", 80), 1, false)).await;
        answer.unwrap();
        assert_eq!(io, (0, 0));
    }
    let core = start(&p).await;
    assert_eq!(
        mixed(&core, venue.clone(), buy("shared", 69))
            .await
            .unwrap_err()
            .code,
        ErrorCode::InsufficientBalance
    );
    let uid = venue.bucket();
    crate::storage::cex_funds_original::observed(
        core.inner.deps.db.ledger(),
        &uid,
        "exchange-ordinary-first",
        32.into(),
        json!({"source":"synthetic-native-event"}),
    )
    .await
    .unwrap();
    let (answer, io) = count_io(order(
        &core,
        venue.clone(),
        buy("after-disable", 80),
        1,
        false,
    ))
    .await;
    answer.unwrap();
    assert_eq!(io, (0, 0));
    let before = venue.posts.load(Ordering::SeqCst);
    order(&core, venue.clone(), buy("ordinary-first", 80), 1, false)
        .await
        .unwrap();
    assert_eq!(venue.posts.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn confirmed_other_currency_with_an_old_key_does_not_charge_this_bucket() {
    use crate::core::{deal::Deal, types::Direction};
    use crate::storage::cex_funds_watch::Prior;
    let p = dir();
    let core = start(&p).await;
    let venue = Arc::new(Spot::default());
    let q = buy("other-currency", 80);
    let mut d = Deal::new(
        q.deal_id.clone(),
        Direction {
            asset: q.asset.clone(),
            buy_on: q.venue.clone(),
            sell_on: VenueId("dex".into()),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        },
        json!({}),
        Decimal::ZERO,
    );
    let foreign = Prior {
        action: "archived-foreign".into(),
        request: q,
        owner: "retired-credential".into(),
        lookup: PendingRef::order("X-USDC", "original-foreign", 80.into(), &crate::core::types::Cash::Base),
        currency: Some("USDC".into()),
        limit: None,
        fill: None,
    };
    d.plan["cash_legacy_ioc"] = json!([foreign]);
    crate::core::persist::save_deal(&core.inner.deps.db, &d)
        .await
        .unwrap();
    mixed(&core, venue.clone(), buy("base", 80)).await.unwrap();
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn protected_unknown_poll_uses_only_original_native_account_and_original_client() {
    let core = start(&dir()).await;
    let venue = Arc::new(Spot::default());
    let req = buy("lost", 80);
    *venue.unknown.lock().unwrap() = true;
    let err = mixed(&core, venue.clone(), req.clone()).await.unwrap_err();
    let p = err.pending.unwrap();
    let key = p.cash_action.as_deref().unwrap();
    assert!(
        resolve(&core, venue.as_ref(), &req, &p, key)
            .await
            .unwrap()
            .is_none()
    );
    *venue.unknown.lock().unwrap() = false;
    *venue.account.lock().unwrap() = "different-uid".into();
    assert_eq!(
        resolve(&core, venue.as_ref(), &req, &p, key)
            .await
            .unwrap_err()
            .code,
        ErrorCode::OutcomeUnknown
    );
    *venue.account.lock().unwrap() = "original-uid".into();
    let fill = resolve(&core, venue.as_ref(), &req, &p, key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fill.venue_ref, "exchange-lost");
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_known_local_failure_before_dispatch_releases_only_the_owned_original() {
    let core = start(&dir()).await;
    let venue = Arc::new(Spot::default());
    *venue.reject_before_wire.lock().unwrap() = true;
    let q = buy("failed-before-send", 80);
    assert_eq!(
        mixed(&core, venue.clone(), q.clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotConfigured
    );
    assert!(!core.inner.deps.db.ledger().cash_watch.unresolved("bingx"));
    assert!(
        intent::load(&core.inner.deps.db, "mixed-buy")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(venue.posts.load(Ordering::SeqCst), 0);
    *venue.reject_before_wire.lock().unwrap() = false;
    mixed(&core, venue.clone(), q).await.unwrap();
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn prepared_kucoin_fee_at_the_bsc_budget_boundary_preserves_the_ordinary_order() {
    use crate::core::{deal::Deal, types::Direction};
    let core = start(&dir()).await;
    core.inner
        .deps
        .settings
        .set(
            "venue.quote_asset",
            Scope::Venue("kucoin".into()),
            Some(json!("USDT")),
            "test",
        )
        .await
        .unwrap();
    let venue = Arc::new(Spot {
        id: "kucoin",
        ..Spot::default()
    });
    core.inner.deps.gw.register(venue.clone()).await;
    let book: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/cex_samples_2026_11_04/kucoin_orderbook_level2_20_CAKE-USDT.json"
    ))
    .unwrap();
    let symbols: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/cex_samples_2026_11_04/kucoin_symbols_v2.json"
    ))
    .unwrap();
    let market = crate::venues::kucoin::symbols::parse_list(&symbols["data"], "USDT")
        .unwrap()
        .0;
    let worst = serde_json::from_value::<Decimal>(book["data"]["asks"][1][0].clone()).unwrap();
    let mut req = buy("bsc-budget", 10);
    req.venue = venue.id();
    req.asset.ticker = "CAKE".into();
    let (qty, limit) = crate::venues::kucoin::order_rules::check_rules(
        &market["CAKE"],
        Side::Buy,
        req.qty,
        worst,
        "IOC",
    )
    .unwrap();
    (req.qty, req.worst_price) = (qty, crate::core::types::OwnPx::for_test(limit));
    *venue.fee_rate.lock().unwrap() = Decimal::new(1, 3);
    let budget = Decimal::new(1896895, 5);
    let mut deal = Deal::new(
        req.deal_id.clone(),
        Direction {
            asset: req.asset.clone(),
            buy_on: req.venue.clone(),
            sell_on: VenueId("bsc_dex".into()),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        },
        json!({"size":{"budget":budget}}),
        Decimal::ZERO,
    );
    opening(&core, &mut deal, req.qty, req.worst_price, budget).await;
    assert_eq!(
        serde_json::from_value::<Decimal>(deal.plan[OPENING]["cap"].clone()).unwrap(),
        budget
    );
    crate::core::ledger::save(&core, &deal).await;
    let (result, io) = count_io(order(&core, venue.clone(), req.clone(), 1, false)).await;
    result.unwrap();
    assert_eq!(io, (0, 0));
    assert_eq!(venue.reads.load(Ordering::SeqCst), 0);
    // Тот же исходный бюджет, настоящая смена таксы на границе между планом и prepared POST.
    req.deal_id = "bsc-rate-changed".into();
    deal.id = req.deal_id.clone();
    crate::core::ledger::save(&core, &deal).await;
    *venue.fee_rate.lock().unwrap() = Decimal::new(2, 3);
    let (result, io) = count_io(order(&core, venue.clone(), req.clone(), 1, false)).await;
    result.unwrap();
    assert_eq!(io, (0, 1));
    assert_eq!(venue.reads.load(Ordering::SeqCst), 0);
    let keys = super::cold::unadopted(core.inner.deps.db.ledger(), &req.venue)
        .await
        .unwrap();
    assert_eq!(
        keys[&cash_key(&req, 1, None).unwrap()]
            .limit
            .as_ref()
            .unwrap()
            .1,
        Decimal::new(189879, 4)
    );
    assert_eq!(venue.posts.load(Ordering::SeqCst), 2);
}

/// Решение 770, П0-К: старая база, KuCoin в валюте `quote`, валюта сети по умолчанию (bsc_dex) — `net` или не задана.
/// На счёте 500, проданная сделка ждёт возврата 300 с KuCoin. Возвращает: исход покупки на `cap` и число отправок.
async fn buy_beside_pending_return(
    quote: &'static str,
    net: Option<&str>,
    cap: i64,
) -> (GatewayResult<TradeResult>, usize) {
    use crate::core::{
        cash_return_state::UsdtReturn,
        deal::{Deal, Step},
        types::Direction,
    };
    let core = start(&dir()).await;
    let settings = &core.inner.deps.settings;
    settings
        .set(
            "venue.quote_asset",
            Scope::Venue("kucoin".into()),
            Some(json!(quote)),
            "test",
        )
        .await
        .unwrap();
    if let Some(net) = net {
        settings
            .set(
                "dex.net_currency",
                Scope::Venue("bsc_dex".into()),
                Some(json!(net)),
                "test",
            )
            .await
            .unwrap();
    }
    assert_eq!(
        crate::core::net_cash::of_venue(&core, &VenueId("kucoin".into())).ok(),
        net.map(str::to_string)
    );
    let kucoin = VenueId("kucoin".into());
    let mut d = Deal::new(
        "sold-on-kucoin".into(),
        Direction {
            asset: buy("x", 1).asset,
            buy_on: VenueId("bingx".into()),
            sell_on: kucoin.clone(),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        },
        json!({}),
        Decimal::ZERO,
    );
    // Шаг «закрыта» ставит только ledger::finish (core_close_guard.rs); бронь смотрит на незаконченную часть возврата.
    d.step = Step::Selling;
    d.usdt_return = Some(UsdtReturn::Pending {
        amount: 300.into(),
        from: kucoin.clone(),
        to: VenueId("bingx".into()),
        cur: None,
        no: None,
        unasked: false,
    });
    crate::core::persist::save_deal(&core.inner.deps.db, &d)
        .await
        .unwrap();
    let venue = Arc::new(Spot {
        id: "kucoin",
        currency: quote,
        balance: std::sync::Mutex::new(500.into()),
        ..Spot::default()
    });
    // До П0-К в чтение брони уходила валюта сети (of_venue): возврат в ней виден, только если она равна валюте корзины.
    let before = crate::core::net_cash::of_venue(&core, &kucoin).ok();
    let bucket = venue.bucket();
    let seen = core
        .inner
        .deps
        .db
        .ledger()
        .read(move |c| Ok(crate::core::cash_holds::read(c, &bucket, before.as_deref())))
        .await
        .unwrap()
        .unwrap()
        .other;
    let expected = if net == Some(quote) { 300 } else { 0 };
    assert_eq!(seen, Decimal::from(expected));
    let mut req = buy("next", cap);
    req.venue = kucoin;
    let out = mixed(&core, venue.clone(), req).await;
    (out, venue.posts.load(Ordering::SeqCst))
}

/// Бот Base: валюта KuCoin — USDC, валюта сети по умолчанию — USDT. До П0-К возврат 300 USDC не вычитался.
#[tokio::test]
async fn legacy_db_other_net_counts_pending_return() {
    let (out, posts) = buy_beside_pending_return("USDC", Some("USDT"), 300).await;
    assert_eq!(out.unwrap_err().code, ErrorCode::InsufficientBalance);
    assert_eq!(posts, 0);
    let (out, posts) = buy_beside_pending_return("USDC", Some("USDT"), 200).await;
    out.unwrap();
    assert_eq!(posts, 1);
}

/// Бот BSC: валюта биржи и сети — USDT, поведение прежнее: возврат вычитается, свободные 200 доступны.
#[tokio::test]
async fn legacy_db_default_net_unchanged() {
    let (out, posts) = buy_beside_pending_return("USDT", Some("USDT"), 300).await;
    assert_eq!(out.unwrap_err().code, ErrorCode::InsufficientBalance);
    assert_eq!(posts, 0);
    let (out, posts) = buy_beside_pending_return("USDT", Some("USDT"), 200).await;
    out.unwrap();
    assert_eq!(posts, 1);
}

/// Валюта сети по умолчанию не задана (процесс только Base): возврат всё равно вычитается.
#[tokio::test]
async fn return_without_net_currency_is_counted() {
    let (out, posts) = buy_beside_pending_return("USDC", None, 300).await;
    assert_eq!(out.unwrap_err().code, ErrorCode::InsufficientBalance);
    assert_eq!(posts, 0);
}

/// Решение 770, П5.1: KuCoin с двумя валютами — 500 USDT (основная) и 100 USDC.
async fn two_currencies(p: &Path) -> (Core, Arc<Spot>) {
    let core = start(p).await;
    for (name, val) in [("venue.quote_asset", json!("USDT")), ("venue.quote_list", json!(["USDT", "USDC"]))] {
        core.inner.deps.settings.set(name, Scope::Venue("kucoin".into()), Some(val), "test").await.unwrap();
    }
    let venue = Arc::new(Spot {
        id: "kucoin",
        balance: std::sync::Mutex::new(500.into()),
        second: std::sync::Mutex::new(Some(100.into())),
        ..Spot::default()
    });
    core.inner.deps.gw.register(venue.clone()).await;
    (core, venue)
}
fn for_usdc(id: &str, cap: i64) -> TradeRequest {
    TradeRequest { venue: VenueId("kucoin".into()), cash: crate::core::types::Cash::Named("USDC".into()), ..buy(id, cap) }
}
fn for_usdt(id: &str, cap: i64) -> TradeRequest {
    TradeRequest { venue: VenueId("kucoin".into()), ..buy(id, cap) }
}
/// Брони базы: (сделка, валюта, предел).
async fn claims(core: &Core) -> Vec<(String, String, String)> {
    let read = |c: &mut rusqlite::Connection| {
        let mut q = c.prepare("SELECT deal, json_extract(bucket,'$[2]'), cap FROM cex_funds ORDER BY deal")?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()
    };
    core.inner.deps.db.ledger().read(read).await.unwrap()
}
/// Покупка X/USDC с неизвестным исходом держит 60 USDC: вторая на те же деньги отказана, деньги другой валюты не трогает и не занимает — и
/// после перезапуска; возврат USDC вычитается из USDC, возврат USDT — из USDT.
#[tokio::test]
async fn kucoin_buy_in_second_currency() {
    let p = dir();
    let row = |deal: &str, cur: &str, cap: &str| (deal.to_string(), cur.to_string(), cap.to_string());
    let no = |r: GatewayResult<TradeResult>| r.unwrap_err().code;
    let venue = {
        let (core, venue) = two_currencies(&p).await;
        *venue.unknown.lock().unwrap() = true;
        assert_eq!(no(mixed(&core, venue.clone(), for_usdc("first", 60)).await), ErrorCode::OutcomeUnknown);
        assert_eq!(claims(&core).await, [row("first", "USDC", "60")]);
        *venue.unknown.lock().unwrap() = false;
        assert_eq!(no(order(&core, venue.clone(), for_usdc("same-money", 60), 1, false).await), ErrorCode::InsufficientBalance);
        // 500 USDT броня в USDC не занимает; больше, чем есть USDT, чужими USDC не покрыть.
        assert_eq!(no(order(&core, venue.clone(), for_usdt("too-much", 501), 1, false).await), ErrorCode::InsufficientBalance);
        order(&core, venue.clone(), for_usdt("main", 500), 1, false).await.unwrap();
        assert_eq!(claims(&core).await, [row("first", "USDC", "60"), row("main", "USDT", "500")]);
        venue
    };
    let core = start(&p).await;
    assert_eq!(no(order(&core, venue.clone(), for_usdc("after-restart", 41), 1, false).await), ErrorCode::InsufficientBalance);
    order(&core, venue.clone(), for_usdc("rest", 40), 1, false).await.unwrap();
    assert_eq!(venue.posts.load(Ordering::SeqCst), 3);
}
/// Возврат занимает свою валюту и на пути с бронью: 30 USDC — из USDC, часть без валюты (прежняя запись) — из основной.
#[tokio::test]
async fn kucoin_return_holds_its_currency() {
    use crate::core::{cash_return_state::UsdtReturn, deal::{Deal, Step}, types::Direction};
    let (core, venue) = two_currencies(&dir()).await;
    let (at, to) = (venue.id(), VenueId("bingx".into()));
    let dir = Direction { asset: buy("x", 1).asset, buy_on: to.clone(), sell_on: at.clone(), buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base };
    let mut d = Deal::new("sold".into(), dir, json!({}), Decimal::ZERO);
    d.step = Step::Selling;
    d.usdt_return = Some(UsdtReturn::Pending { amount: 30.into(), from: at, to, cur: Some("USDC".into()), no: None, unasked: false });
    crate::core::persist::save_deal(&core.inner.deps.db, &d).await.unwrap();
    d.id = "sold-before".into();
    if let Some(UsdtReturn::Pending { amount, cur, .. }) = &mut d.usdt_return {
        (*amount, *cur) = (40.into(), None);
    }
    crate::core::persist::save_deal(&core.inner.deps.db, &d).await.unwrap();
    assert_eq!(mixed(&core, venue.clone(), for_usdc("x", 71)).await.unwrap_err().code, ErrorCode::InsufficientBalance);
    mixed(&core, venue.clone(), for_usdc("x", 70)).await.unwrap();
    assert_eq!(mixed_as(&core, venue.clone(), for_usdt("y", 461)).await.unwrap_err().code, ErrorCode::InsufficientBalance);
    mixed_as(&core, venue.clone(), for_usdt("z", 460)).await.unwrap();
}
/// mixed со своим внешним ключом: вторая покупка того же ядра.
async fn mixed_as(core: &Core, spot: Arc<Spot>, req: TradeRequest) -> GatewayResult<TradeResult> {
    let key = format!("mixed-{}", req.deal_id);
    let sent = intent::Request::Order(Box::new(req.clone()));
    intent::scope(&core.inner.deps.db, &key, sent, order(core, spot, req, 1, true)).await
}
/// Запись открытия — валюта пары и предел по её цене; до 770 здесь была бы основная валюта биржи. Сверка подписанта знает её же.
#[tokio::test]
async fn kucoin_cap_is_own_price() {
    use crate::core::{deal::Deal, types::Direction};
    let (core, venue) = two_currencies(&dir()).await;
    *venue.fee_rate.lock().unwrap() = Decimal::new(1, 3);
    let mut req = for_usdc("own", 10);
    req.worst_price = crate::core::types::OwnPx::for_test(Decimal::new(2, 0));
    let dir = Direction { asset: req.asset.clone(), buy_on: venue.id(), sell_on: VenueId("bsc_dex".into()), buy_cash: req.cash.clone(), sell_cash: crate::core::types::Cash::Base };
    let mut d = Deal::new("own".into(), dir, json!({"size": {"budget": "10"}}), Decimal::ZERO);
    opening(&core, &mut d, req.qty, req.worst_price, 1.into()).await;
    let saved: crate::storage::cex_funds_watch::Opening = serde_json::from_value(d.plan[OPENING].clone()).unwrap();
    assert_eq!((saved.currency.as_str(), saved.cap), ("USDC", Decimal::new(2002, 2)));
    crate::core::ledger::save(&core, &d).await;
    order(&core, venue.clone(), req, 1, false).await.unwrap();
    // Та же сделка просит другую валюту, чем записано при открытии, — ордера нет.
    let other = TradeRequest { deal_id: "own".into(), ..for_usdt("own", 10) };
    assert_eq!(order(&core, venue.clone(), other, 2, false).await.unwrap_err().code, ErrorCode::NotConfigured);
    assert_eq!(venue.posts.load(Ordering::SeqCst), 1);
}
/// База прежней сборки: индекс брони — под старым именем и со старым условием. Новая сборка ставит свой, снимает старый, прежние брони и
/// возвраты видны; откат: прежняя сборка сама создаёт свой индекс и читает те же обязательства; снова новая — то же. Ни на одном шаге бронь не
/// потеряна, а повтор той же покупки не создаёт сделке второй.
#[tokio::test]
async fn kucoin_buy_on_previous_build_db() {
    const PREV: &str = include_str!("../../tests/data/multicur_770/cex_funds_held_prev.sql");
    fn indexes(c: &rusqlite::Connection) -> rusqlite::Result<Vec<String>> {
        let mut q = c.prepare("SELECT name FROM sqlite_master WHERE type='index' AND name LIKE 'cex_funds_held%' ORDER BY name")?;
        q.query_map([], |r| r.get(0))?.collect()
    }
    let p = dir();
    let venue = {
        let (core, venue) = two_currencies(&p).await;
        *venue.unknown.lock().unwrap() = true;
        mixed(&core, venue.clone(), for_usdc("first", 60)).await.unwrap_err();
        *venue.unknown.lock().unwrap() = false;
        // Обязательство, которое прежняя сборка ищет через индекс: возврат 1 USDT.
        let mut d = crate::core::deal::Deal::new(
            "sold".into(),
            crate::core::types::Direction { asset: buy("x", 1).asset, buy_on: VenueId("bingx".into()), sell_on: venue.id(), buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base },
            json!({}),
            Decimal::ZERO,
        );
        d.step = crate::core::deal::Step::Selling;
        d.usdt_return = Some(crate::core::cash_return_state::UsdtReturn::Pending { amount: 1.into(), from: venue.id(), to: VenueId("bingx".into()), cur: None, no: None, unasked: false });
        crate::core::persist::save_deal(&core.inner.deps.db, &d).await.unwrap();
        let previous = |c: &rusqlite::Connection| {
            c.execute_batch(&format!("DROP INDEX {}; CREATE INDEX cex_funds_held_deals ON core_state(id) WHERE {PREV}", funds::HOLD_INDEX))?;
            indexes(c)
        };
        assert_eq!(core.inner.deps.db.ledger().write(move |c| previous(c)).await.unwrap(), ["cex_funds_held_deals"]);
        venue
    };
    let core = start(&p).await;
    let ledger = core.inner.deps.db.ledger();
    assert_eq!(ledger.read(|c| indexes(c)).await.unwrap(), [funds::HOLD_INDEX]);
    let before = claims(&core).await;
    assert_eq!(before.len(), 1);
    assert_eq!(order(&core, venue.clone(), for_usdc("again", 60), 1, false).await.unwrap_err().code, ErrorCode::InsufficientBalance);
    order(&core, venue.clone(), for_usdc("next", 40), 1, false).await.unwrap();
    // Откат: прежняя сборка при запуске создаёт свой индекс; её чтение с INDEXED BY идёт рядом с новым.
    let back = |c: &rusqlite::Connection| {
        c.execute_batch(&format!("CREATE INDEX IF NOT EXISTS cex_funds_held_deals ON core_state(id) WHERE {PREV}"))?;
        let seen: i64 = c.prepare(&format!("SELECT count(*) FROM core_state INDEXED BY cex_funds_held_deals WHERE {PREV}"))?.query_row([], |r| r.get(0))?;
        Ok::<_, rusqlite::Error>((seen, indexes(c)?))
    };
    let (seen, names) = ledger.write(move |c| back(c)).await.unwrap();
    assert_eq!((seen, names), (1, vec!["cex_funds_held_deals".to_string(), funds::HOLD_INDEX.to_string()]), "возврат виден прежнему чтению");
    let both = claims(&core).await;
    assert_eq!(both, [before[0].clone(), ("next".into(), "USDC".into(), "40".into())]);
    // Повтор той же покупки на базе с обоими индексами и — после нового запуска — снова с одним: бронь у сделки одна, второго ордера нет.
    *venue.unknown.lock().unwrap() = true;
    let posts = venue.posts.load(Ordering::SeqCst);
    assert_eq!(mixed(&core, venue.clone(), for_usdc("first", 60)).await.unwrap_err().code, ErrorCode::OutcomeUnknown);
    assert_eq!(claims(&core).await, both);
    drop(core);
    let core = start(&p).await;
    assert_eq!(core.inner.deps.db.ledger().read(|c| indexes(c)).await.unwrap(), [funds::HOLD_INDEX]);
    assert_eq!(mixed(&core, venue.clone(), for_usdc("first", 60)).await.unwrap_err().code, ErrorCode::OutcomeUnknown);
    assert_eq!(claims(&core).await, both);
    assert_eq!(venue.posts.load(Ordering::SeqCst), posts);
}
