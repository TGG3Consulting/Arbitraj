//! Файл: tests/mids_750_flip.rs
//! Что проверяет: решение 750 — список промежуточных сменили, и пул «MARSCOIN — SPCXB» лёг в реестр другой монетой (так было 28.12 в
//! 11:38, когда SPCXB убрали из списка). Через настоящую подписку рынка (pools/market.rs subscribe):
//! - сторона сменилась — итоги проверок пула, сверенные стороны, глубина и налоги сделки в нём стёрты, опоздавшая проба прежней
//!   подписки не записывается; прочие пулы не тронуты;
//! - пул пропал и вернулся той же монетой — итоги целы, новой пробы не нужно;
//! - сверка с квотером, начатая до переворота, после него не записывается (check/quoter_one.rs).
//!
//! Узел — заглушка (tests/asleep_common/net.rs). Кто вызывает: cargo test. От чего зависит: tests/{asleep_common, mids_750_common}.

mod asleep_common;
mod mids_750_common;
mod route_common;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use axum::{Json, Router, routing::post};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, VenueId};
use arb::gateway::contract::VenueKind;
use arb::settings::accounts::ROW_DEX_DEX;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::deal_taxes::DealTax;
use arb::venues::bsc_dex::check::quoter_one;
use arb::venues::bsc_dex::pools::market;
use asleep_common::{Stand, on_bot_stack, with};
use mids_750_common::{MARS, PAIR, PCS, SPCXB, USDT, asset, pool_taxes, scene, zero};

/// Подписка рынка: монеты `coins` и список промежуточных `mids`; её задачи сразу остановлены — итоги меняет только она сама.
async fn subscribe(s: &Stand, coins: &[(&str, Address)], mids: &[Address]) {
    let list: Vec<String> = mids.iter().map(|a| format!("{a:#x}")).collect();
    s.set("dex.intermediate_tokens", json!(list)).await;
    let assets: Vec<Asset> = coins.iter().chain(&[("USDT", USDT)]).map(|(t, a)| asset(t, *a)).collect();
    let tasks = market::subscribe(&s.p, &s.parts.scanned, &s.parts.wake, assets).await;
    for t in tasks.unwrap_or_else(|e| panic!("подписка: {}", e.message)) {
        t.abort();
    }
}

/// Стенд случая: пара лежит как (MARSCOIN, SPCXB), проверена, глубина посчитана, у сделки есть свои налоги в ней.
async fn stand() -> Stand {
    let s = with(scene(true).await, HashMap::new()).await;
    for (n, v) in [("dex.pools_per_sub", json!(50)), ("bsc.blocks_poll_ms", json!(200))] {
        s.set(n, v).await;
    }
    s.p.reg.set_verified(&PAIR, 3);
    let e = s.entry(&PAIR);
    s.p.reg.depth().depth(&s.p.ctx, &s.p.reg, &s.p.tokens, &e, 18).expect("глубина пары");
    let check = CoinCheck {
        venue: VenueId("bsc_dex".into()), asset: asset("SPCXB", SPCXB), taxes: CheckState::Known(zero()), source: "тест".into(),
        checked_at: None, wait: None,
    };
    let pools = [(PAIR, Some(pool_taxes(Decimal::ONE, Decimal::TWO)))].into();
    s.p.checks.put_deal("сделка", SPCXB, DealTax { account: "счёт".into(), check, pools });
    s
}

const ALL: [(&str, Address); 2] = [("MARSCOIN", MARS), ("SPCXB", SPCXB)];

#[test]
fn a_flipped_market_pool_forgets_its_sides() {
    on_bot_stack(async {
        let s = stand().await;
        let before = Instant::now();
        subscribe(&s, &ALL, &[SPCXB, MARS]).await;
        assert_eq!(s.entry(&PAIR).coin, MARS, "список тот же — запись та же");
        assert!(s.p.checks.pool_arc(&PAIR).taxes.is_some() && s.p.reg.verified().get(&PAIR) == 3);

        subscribe(&s, &ALL, &[MARS]).await;
        assert!(s.p.reg.get(&PAIR).is_none_or(|e| e.coin == SPCXB), "запись прежней монеты снята");
        let f = s.p.checks.pool_arc(&PAIR);
        assert!(f.taxes.is_none() && f.gas_buy.is_none() && f.gas_sell.is_none(), "налоги и газ прежних сторон: {f:?}");
        assert!(f.quoter.buy.is_none() && f.quoter.sell.is_none(), "сверка прежних сторон");
        assert_eq!(s.p.reg.verified().get(&PAIR), 0);
        assert!(s.p.reg.depth().last(&PAIR).is_none(), "глубина прежних сторон");
        assert!(s.p.checks.with_deal("сделка", Some("счёт")).pool_arc(&PAIR).taxes.is_none(), "налоги сделки прежних сторон");
        // Проба прежней подписки, начатая до переворота, кончилась после него.
        assert!(!s.p.checks.probed(&PAIR, before, |f| f.gas_buy = Some(1)));
        assert!(s.p.checks.pool_arc(&PAIR).gas_buy.is_none());
        assert!(s.p.checks.pool_arc(&PCS).taxes.is_some(), "прочие пулы не тронуты");
    });
}

#[test]
fn a_pool_back_on_the_same_side_keeps_its_checks() {
    on_bot_stack(async {
        let s = stand().await;
        subscribe(&s, &[], &[SPCXB, MARS]).await;
        assert!(s.p.reg.get(&PAIR).is_none(), "монет в подписке нет — запись снята");
        subscribe(&s, &ALL, &[SPCXB, MARS]).await;
        let f = s.p.checks.pool_arc(&PAIR);
        assert!(f.taxes.is_some() && f.gas_buy.is_some() && matches!(f.quoter.sell, Some(Ok(()))), "{f:?}");
        assert_eq!(s.p.reg.verified().get(&PAIR), 3);
    });
}

/// Узел, который через 400 мс отвечает ошибкой: сверка его ждёт.
async fn slow_node() -> String {
    let reply = |Json(b): Json<Value>| async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let one = |v: &Value| json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32603, "message": "internal error"}});
        Json::<Value>(b.as_array().map_or_else(|| one(&b), |l| l.iter().map(one).collect()))
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    url
}

/// Сверка с квотером началась на прежней записи, а кончилась после переворота: её итог — чужих сторон, не пишется.
#[test]
fn a_late_quoter_check_is_not_written_to_the_other_side() {
    on_bot_stack(async {
        for flips in [false, true] {
            let s = stand().await;
            for (n, v) in [("check.probe_usdt", json!("100")), ("dex.quoter_max_diff_pct", json!("1"))] {
                s.set(n, v).await;
            }
            // Сумма сверки — наш максимум на сделку строки «DEX ↔ DEX» (check/quoter_amount.rs): без неё до узла сверка не доходит.
            let (store, dir) = (&s.p.ctx.settings, Scope::VenueDir("dex_dex".into()));
            store.venue_kinds().set([(s.p.ctx.venue().0, VenueKind::Dex)]);
            store.accounts().add("w1", "тест", "wallet.w1.key", s.p.ctx.place.id, "тест").await.unwrap();
            store.accounts().map_set(ROW_DEX_DEX, Some("w1"), "тест").await.unwrap();
            store.set("money.max_per_trade_usd", dir, Some(json!("100")), "тест").await.unwrap();
            s.set("bsc.node_http_url", json!(slow_node().await)).await;
            let started = Instant::now();
            let flip = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if flips {
                    let mut e = s.entry(&PAIR);
                    s.p.reg.retain(|x| x.pool.reference != PAIR);
                    s.p.checks.update_pool(&PAIR, |f| *f = Default::default());
                    (e.coin, e.usdt) = (e.usdt, e.coin);
                    s.p.reg.put(e);
                }
            };
            let (done, ()) = tokio::join!(quoter_one::run_one(&s.p, &PAIR, false, None), flip);
            assert!(started.elapsed() > Duration::from_millis(300), "сверка узел не ждала: {done:?}, {:?}", s.p.checks.pool_arc(&PAIR).quoter);
            assert_eq!(done.is_none(), flips, "{done:?}");
            let q = s.p.checks.pool_arc(&PAIR).quoter.clone();
            assert_eq!(q.buy.is_none() && q.sell.is_none(), flips, "перевёрнута = {flips}: {q:?}");
        }
    });
}
