//! Файл: tests/core_partial_choose_588.rs
//! Что делает: решение 588 — выбор пути частичной покупки (partial::choose) целиком, пока на площадке продажи не разобрана
//! другая сделка той же монеты: ожидание начинается само, запись с кнопками появляется после записи сделки в базу (М1),
//! нажатие кончает выбор без пути, без нажатия разбор другой сделки кончает ожидание прежним выбором.
//! Данные — запись: CAKE, сеть BEP20 BingX (комиссия 0.2, минимум 0.22 — tests/usdt277_common); σ, налог 0 и настройки
//! расчёта — параметры теста (в записях их нет); котировок в записи нет — после разбора оба пути отказывают.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/usdt277_common, tests/replay_587_common.

mod replay_587_common;
mod usdt277_common;

use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::address;
use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual_own::partial_wait::{Kind, press, waits};
use arb::core::partial::{Choice, choose};
use arb::core::registry::{CoinEntry, Presence};
use arb::core::ticker_index::index_of;
use arb::core::types::*;
use arb::gateway::contract::VenueKind;
use replay_587_common::orders::request;
use replay_587_common::{Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use usdt277_common::{apply, bingx_usdt, set, start, usdt_taxes, v};

fn cake() -> Asset {
    let contract = Some(address!("0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"));
    Asset { chain: None, ticker: "CAKE".into(), contract }
}

/// Монета справочника: BingX с сетью из записи и DEX.
fn entry() -> CoinEntry {
    let info = bingx_usdt().0.into_iter().find(|n| n.asset == cake()).unwrap();
    let p = |id: &str, info: Option<CoinNetworkInfo>| Presence {
        venue: v(id),
        ticker: "CAKE".into(),
        network: Some("BEP20".into()),
        can_receive: true,
        can_send: true,
        can_buy: true,
        can_sell: true,
        excluded: vec![],
        info,
        via: None,
    };
    CoinEntry {
        asset: cake(),
        presence: vec![p("bingx", Some(info)), p("bsc_dex", None)],
        block: None,
        problem: None,
        wait: None,
        cex_cex: None,
        cex_cex_off: vec![],
        cex_cex_deny: vec![],
    }
}

/// Ядро, в котором расчёт «довезти» CAKE bingx → bsc_dex собирается до котировки продажи.
async fn stand(name: &str) -> Core {
    let core = start(name).await;
    for (id, name, val) in [
        (None, "usdt_return.mode", json!("separate")),
        (None, "profit.sigma_window_min", json!(60)),
        (None, "profit.price_move_k", json!("1")),
        (Some("bingx"), "profit.transit_mode", json!("manual")),
        (Some("bingx"), "profit.transit_manual_s", json!(40)),
        (Some("bingx"), "venue.networks_stale_s", json!(3600)),
        (Some("bingx"), "venue.quote_asset", json!("USDT")),
        (Some("bsc_dex"), "venue.quote_asset", json!("USDT")),
        (Some("bsc_dex"), "venue.bsc_network", json!("BEP20")),
        (Some("bsc_dex"), "dex.net_currency", json!("USDT")),
        (Some("bsc_dex"), "profit.liquidity_share_h", json!("0.5")),
    ] {
        set(&core, id, name, val).await;
    }
    let wallets = core.inner.deps.settings.accounts();
    wallets.add("w1", "Кошелёк", "dex.w1", "w1", "тест").await.unwrap();
    wallets.map_set("bingx", Some("w1"), "тест").await.unwrap();
    core.inner.coins.write().unwrap().live = Arc::new(vec![entry()]);
    *core.inner.tickers.write().unwrap() = index_of(&[entry()]);
    apply(&core, CoinCheck {
        venue: v("bsc_dex"),
        asset: cake(),
        taxes: CheckState::Known(usdt_taxes()),
        source: "параметр теста".into(),
        checked_at: Some(chrono::Utc::now()),
        wait: None,
    });
    let now = chrono::Utc::now();
    for (s, p) in [(20, "1.500"), (10, "1.501")] {
        let at = now - chrono::Duration::seconds(s);
        let mut vol = core.inner.vol.lock().unwrap();
        vol.sample(&v("bsc_dex"), &cake(), Side::Sell, &v("bingx"), p.parse().unwrap(), at, Some(60));
    }
    for (id, kind) in [("bingx", VenueKind::Cex), ("bsc_dex", VenueKind::Dex)] {
        core.inner.deps.gw.register(Arc::new(Replay::new(id, kind, Tape::default()))).await;
    }
    core
}

/// Частичная покупка 20 CAKE на BingX; `unsure` — сделка с неизвестным исходом продажи на DEX.
fn bought(id: &str, unsure: bool) -> Deal {
    let direction = Direction { asset: cake(), buy_on: v("bingx"), sell_on: v("bsc_dex") };
    let mut x = Deal::new(id.into(), direction, json!(null), Decimal::ONE);
    (x.qty, x.invested) = (Decimal::from(20), Decimal::from(30));
    if unsure {
        (x.at, x.step, x.sale_unsure) = (v("bsc_dex"), Step::Halted, true);
        return x;
    }
    let mut request = request(id, &v("bingx"), &cake(), Decimal::from(40));
    request.side = Side::Buy;
    x.buy = Some(TradeResult {
        request,
        status: TradeStatus::PartiallyFilled,
        filled_qty: x.qty,
        avg_price: Decimal::new(15, 1),
        fees: vec![],
        venue_ref: "b588".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    });
    x
}

/// Ждёт записи с кнопками; к этому времени сделка с причиной ожидания уже в базе.
async fn shown(core: &Core, id: &str) {
    for _ in 0..250 {
        if waits(id).is_some() {
            let all: Vec<Deal> = arb::core::persist::load(&core.inner.deps.db, "deal").await.unwrap();
            let x = all.iter().find(|x| x.id == id).expect("сделка записана раньше кнопок");
            assert!(x.timeline.iter().any(|(_, t)| t.contains("ждёт разбора сделки")));
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("ожидание не началось");
}

#[tokio::test]
async fn press_ends_choice_without_way() {
    let core = stand("c588press").await;
    save(&core, &bought("z1CAKE", true)).await;
    let mut x = bought("p1CAKE", false);
    let got = {
        let mut way = Box::pin(choose(&core, &mut x));
        tokio::select! {
            got = &mut way => panic!("выбор кончился без ожидания: {got:?}"),
            _ = shown(&core, "p1CAKE") => {}
        }
        press(&core, "p1CAKE", Kind::Take, "Тигран").unwrap();
        way.await
    };
    let Choice::Neither(why) = got else { panic!("ждали «ни один путь»: {got:?}") };
    assert!(why.contains("решение человека: «Беру на себя» (Тигран)") && why.contains("z1CAKE"), "{why}");
    assert!(x.taken_unpriced);
}

#[tokio::test]
async fn resolved_deal_ends_wait_with_former_choice() {
    let core = stand("c588free").await;
    let z = bought("z2CAKE", true);
    save(&core, &z).await;
    let mut x = bought("p2CAKE", false);
    let got = {
        let mut way = Box::pin(choose(&core, &mut x));
        tokio::select! {
            got = &mut way => panic!("выбор кончился без ожидания: {got:?}"),
            _ = shown(&core, "p2CAKE") => {}
        }
        let mut z = z.clone();
        z.sale_unsure = false;
        save(&core, &z).await;
        way.await
    };
    let Choice::Neither(why) = got else { panic!("котировок в записи нет: {got:?}") };
    assert!(why.starts_with("довезти: ") && why.contains("продать на A: "), "{why}");
    assert!(!why.contains("решение человека") && !x.taken_unpriced);
    assert!(waits("p2CAKE").is_none(), "записи с кнопками больше нет");
}
