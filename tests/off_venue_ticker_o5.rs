//! Файл: tests/off_venue_ticker_o5.rs
//! Что проверяет: биржу выключили, а сделка на ней не закончена (core/ticker_index.rs; решение судьи О5 по критику П3.2 решения 770 — ошибка
//! старая, у всех ботов): полная пересборка справочника тикер монеты на этой бирже не теряет — стакан, подписка и ордер идут по нему, а не по
//! показному имени. Запуск с выключенной биржей: тикера нет — имя-отказ, с которым ни один адаптер ордер не отправит.
//! Монета — RWA записи (одинаковый адрес у BingX и Gate); имена NMT и NETMIND ПОДСТАВЛЕНЫ в запись сетей: живой случай — та же пара имён.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_registry_common, tests/multicur_pairs_common, arb::core.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;
mod multicur_registry_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::rebuild::rebuild;
use arb::core::types::{Asset, Cash, Direction, Side};
use arb::core::{feed_hold, unsettled, venue_ticker};
use arb::settings::scope::Scope;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, pair, shop};
use multicur_registry_common::live::{core, kinds, pairs};
use multicur_registry_common::v;
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Ядро: одна монета — NMT на BingX, NETMIND на Gate.
async fn renamed(name: &str) -> Core {
    let core = core(name).await;
    let mut nets = core.inner.networks.read().unwrap().clone();
    for (venue, ticker) in [("bingx", "NMT"), ("gate", "NETMIND")] {
        let mut rows = nets[&v(venue)].to_vec();
        rows.retain(|i| ["RWA", "USDT"].contains(&i.asset.ticker.as_str()));
        rows.iter_mut().filter(|i| i.asset.ticker == "RWA").for_each(|i| i.asset.ticker = ticker.into());
        nets.insert(v(venue), Arc::new(rows));
        pairs(&core, venue, vec![(ticker, Cash::Base)]);
    }
    *core.inner.networks.write().unwrap() = nets;
    rebuild(&core).await;
    core
}

fn coin(core: &Core) -> Asset {
    let book = core.inner.coins.read().unwrap().clone();
    book.live.iter().find(|c| c.presence.len() == 2).expect("монета двух бирж").asset.clone()
}

fn keep(core: &Core, x: &Deal) {
    core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
    unsettled::track(core, x);
}

/// Сделка gate → bingx, монеты на bingx.
fn deal(asset: Asset) -> Deal {
    let dir = Direction { asset, buy_on: v("gate"), sell_on: v("bingx"), buy_cash: Cash::Base, sell_cash: Cash::Base };
    let mut x = Deal::new("s1".into(), dir, Value::Null, Decimal::ONE);
    (x.at, x.qty, x.step) = (v("bingx"), Decimal::TEN, Step::Selling);
    x
}

async fn enable(core: &Core, on: bool) {
    core.inner.deps.settings.set("venue.enabled", Scope::Venue("bingx".into()), Some(json!(on)), "тест").await.unwrap();
    rebuild(core).await;
}

#[tokio::test]
async fn ticker_survives_switch_off_until_deal_ends() {
    let core = renamed("o5-off").await;
    let a = coin(&core);
    let on = |core: &Core| venue_ticker::on_venue(core, &a, &v("bingx")).ticker;
    assert_eq!((on(&core), venue_ticker::on_venue(&core, &a, &v("gate")).ticker), ("NMT".to_string(), "NETMIND".to_string()));
    let mut x = deal(a.clone());
    keep(&core, &x);
    enable(&core, false).await;
    assert_eq!(on(&core), "NMT");
    assert_eq!(venue_ticker::asset_by_venue_ticker(&core, &v("bingx"), "NMT"), Some(a.clone()), "событие биржи находит монету");
    let ((want, _), held) = feed_hold::want_disabled(&core, &v("bingx"));
    assert!(held && want.iter().map(|p| p.to_string()).collect::<Vec<_>>() == ["NMT"], "{want:?}");
    let found = |t: &str| arb::core::ask::own_book(&core.inner.market.read().unwrap(), &v("bingx"), t, &Cash::Base).is_some();
    assert!(found(&on(&core)), "стакан продажи находится");
    // Ещё одна пересборка — тикер тот же; биржу включили — он из справочника.
    core.request_rebuild();
    rebuild(&core).await;
    assert_eq!(on(&core), "NMT");
    enable(&core, true).await;
    assert_eq!(on(&core), "NMT");
    enable(&core, false).await;
    // Сделка кончилась: карта выключенную биржу забывает, как раньше, — при следующей смене справочника.
    (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
    keep(&core, &x);
    enable(&core, true).await;
    enable(&core, false).await;
    assert_eq!(venue_ticker::asset_by_venue_ticker(&core, &v("bingx"), "NMT"), None);
}

#[tokio::test]
async fn restart_with_switched_off_exchange_refuses_foreign_name() {
    let first = renamed("o5-restart").await;
    let a = coin(&first);
    let x = deal(a.clone());
    arb::core::persist::save_deal(&first.inner.deps.db, &x).await.unwrap();
    enable(&first, false).await;
    let nets = first.inner.networks.read().unwrap().clone();
    // «Перезапуск»: площадок в реестре нет — виды ставятся вручную, поэтому и сторож запуска зовётся ещё раз.
    let core = Core::start(first.inner.deps.clone()).await;
    assert!(core.inner.deals.lock().unwrap().contains_key("s1"), "сделка загружена");
    *core.inner.kinds.write().unwrap() = kinds();
    arb::core::ticker_index::guard(&core);
    let name = || venue_ticker::on_venue(&core, &a, &v("bingx")).ticker;
    let want = format!("{} (тикер биржи неизвестен: BingX выключена — включите её)", a.ticker);
    assert_eq!(name(), want, "до первой сборки справочника");
    core.inner.networks.write().unwrap().insert(v("gate"), nets[&v("gate")].clone());
    rebuild(&core).await;
    assert_eq!(name(), want, "после сборки");
    // Включили — тикер из справочника биржи.
    core.inner.networks.write().unwrap().insert(v("bingx"), nets[&v("bingx")].clone());
    enable(&core, true).await;
    assert_eq!(name(), "NMT");
}

/// Имя-отказ до биржи не доходит: продажу — лимитную и рыночную — каждый адаптер отклоняет сам, по своему справочнику пар; причина видна в тексте.
#[tokio::test]
async fn no_adapter_sends_order_with_unknown_ticker() {
    let foreign = "NETMIND (тикер биржи неизвестен: BingX выключена — включите её)";
    let check = async |v: &str, x: Arc<dyn arb::gateway::contract::Venue>, mut req: arb::core::types::TradeRequest| {
        req.asset.ticker = foreign.into();
        for market in [false, true] {
            let got = if market { x.trade_market_sell(req.clone()).await } else { x.trade(req.clone()).await };
            let e = got.expect_err(v);
            assert!(e.message.contains("тикер биржи неизвестен"), "{v}, рыночная {market}: {}", e.message);
        }
    };
    for v in MULTI {
        let s = shop("o5-order", v).await;
        // Справочник пар загружен: отказ — о паре, а не о справочнике.
        let on = pair(multicur_pairs_common::coin(v), BASE);
        let _rx = s.subscribe(vec![on.clone()], &[]).await;
        check(v, s.x.clone(), s.ask(&on, Side::Sell)).await;
        assert!(s.orders().is_empty(), "{v}: {:?}", s.orders());
    }
    let e = bench::env("o5-order", "coinex", None, None).await;
    check("coinex", bench::venue(&e, "coinex"), bench::ask("coinex", Side::Sell)).await;
    assert!(bench::orders(&e, "coinex").is_empty());
}
