//! Файл: tests/multicur_pass_single_770.rs
//! Что делает: решение 770, П3.3 — у бота без списка валют проход монеты и пауза «ждёт пополнения» прежние: порядок направлений и число
//! котировок (какую площадку, сторону и объём спросили), постановки и снятия паузы. Снимки tests/data/multicur_770/single/{pass,hold}.txt
//! сняты этим же тестом на прежней сборке bb8b3282b; там у tests/multicur_guard_common/shim.rs прежняя подпись epoch.
//! Проверка механизма, не запись: стенд покупки tests/multicur_guard_common.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;

use std::time::Duration;

use arb::core::deal::Step;
use arb::core::tick_plan::Run;
use arb::core::types::*;
use arb::core::{Core, credit_event, evaluate, ledger, route_funds as rf, tick};
use arb::gateway::events::MarketEvent;
use deod_661_common::{asset, d, v};
use exec_range_common::alone;
use multicur_guard_common::{Desk, desk, same, shim, way};
use rust_decimal::Decimal;
use serde_json::json;

fn dirs(core: &Core) -> Vec<Direction> {
    let coins = core.inner.coins.read().unwrap();
    arb::core::ticker_index::find(core, &coins, &asset()).expect("монета стенда").directions()
}

fn name(x: &Direction) -> String {
    format!("{} → {}", x.buy_on.0, x.sell_on.0)
}

/// Спрошенные котировки с прошлого раза.
fn asked(t: &Desk) -> String {
    let all = std::mem::take(&mut *t.till.asked.lock().unwrap());
    let one = |(v, s, q): &(String, Side, Decimal)| format!("{v} {s:?} {}", q.round_dp(6).normalize());
    format!("{}: {}", all.len(), all.iter().map(one).collect::<Vec<_>>().join("; "))
}

#[test]
fn single_currency_pass_unchanged() {
    alone(async {
        let t = desk("pass").await;
        t.market();
        t.r.s.coins(true, &["bingx", "poloniex", "bsc_dex"]);
        assert!(t.known());
        let core = &t.r.s.core;
        let mut out = vec![format!("направления: {}", dirs(core).iter().map(name).collect::<Vec<_>>().join("; "))];
        asked(&t);
        for venues in [vec!["bingx"], vec!["poloniex"], vec!["bsc_dex"], vec!["bingx", "poloniex", "bsc_dex"]] {
            for first in [vec![], vec!["bsc_dex"]] {
                let set = |all: &[&str]| all.iter().map(|x| v(x)).collect();
                let run = Run { venues: set(&venues), first: set(&first), ..Default::default() };
                evaluate::evaluate(core, &asset(), &run, chrono::Utc::now()).await;
                out.push(format!("тик {venues:?}, пул {first:?} — {}", asked(&t)));
            }
        }
        // Кадр биржи через поток тика: одна монета, один пересчёт.
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(tick::run(core.clone(), rx));
        for shop in [&t.r.s.bingx, &t.r.s.polo] {
            let mut book = shop.full(&asset(), Side::Sell).book;
            if shop.0.id == "bingx" {
                book.asks = t.till.asks.lock().unwrap().clone();
            }
            book.received_at = chrono::Utc::now();
            tx.send(MarketEvent::Book(book)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            out.push(format!("кадр {} — {}", shop.0.id, asked(&t)));
        }
        same("pass", &out);
    });
}

#[test]
fn single_currency_hold_unchanged() {
    alone(async {
        let t = desk("hold").await;
        let core = &t.r.s.core;
        t.r.s.set("venue.balance_events", Some("bingx"), json!(true)).await;
        rf::clear();
        let mut out = vec![];
        let mut say = |what: &str| {
            let mut all: Vec<String> = rf::list().iter().flat_map(|(v, _, x)| x.iter().map(move |x| format!("{}: {}", v.0, name(x)))).collect();
            all.sort();
            out.push(format!("{what}: {all:?}"));
        };
        let other = Direction { sell_on: v("bsc_dex"), ..way() };
        let hold = || [way(), other.clone()].iter().map(|x| rf::hold(x, shim::epoch(x), chrono::Utc::now())).collect::<Vec<_>>();
        let change = async |ticker: &str, delta: &str| {
            let b = BalanceChange {
                venue: v("bingx"),
                asset: Asset { chain: None, ticker: ticker.into(), contract: None },
                delta: d(delta),
                kind: BalanceKind::Other,
                own: true,
                tx_hash: None,
                at: chrono::Utc::now(),
                source: "составлено".into(),
                account: None,
                log_index: None,
            };
            credit_event::on_change(core, b).await;
        };
        say(&format!("поставлены {:?}", hold()));
        for (ticker, delta) in [("USDC", "50"), ("USDT", "-5"), ("BNB", "1"), ("USDT", "5")] {
            change(ticker, delta).await;
            say(&format!("{ticker} {delta}"));
        }
        let seen = shim::epoch(&way());
        say(&format!("снова {:?}", hold()));
        for (step, bought) in [(Step::Halted, true), (Step::Closed, false), (Step::Closed, true)] {
            let mut deal = deod_661_common::deal("770-HOLD", "1", "1");
            (deal.direction, deal.at) = (way(), way().sell_on);
            if !bought {
                deal.buy = None;
            }
            ledger::finish(core, &mut deal, step, "составлено").await;
            say(&format!("сделка {step:?}, покупка {bought}"));
        }
        say(&format!("со старым счётчиком {}", rf::hold(&way(), seen, chrono::Utc::now())));
        say(&format!("снова {:?}", hold()));
        let n = rf::release(&v("bingx"));
        say(&format!("кнопка, снято {n}"));
        hold();
        rf::clear();
        say("«Старт»");
        same("hold", &out);
    });
}
