//! Файл: tests/multicur_drawdown_single_770.rs
//! Что делает: решение 770, П5.2 — у бота без списка валют просадка, итог дня, «мало денег», сверка, источники ручного перевода и баланс кошелька
//! прежние байт в байт. BSC и Ethereum (USDT), Base (USDC), старая и новая база: слепки трёх видов направлений пустые, с идущими, остановленными
//! и невернувшимися сделками своих и чужих направлений; закрытие и остановка сделки; порог «мало денег» в обе стороны.
//! Снимки tests/data/multicur_770/single/drawdown_*.txt сняты этим же тестом на прежней сборке (коммит правок критиков П8.1 и П5.1, до П5.2).
//! Сделки СОСТАВЛЕНЫ. Кто вызывает: cargo test. От чего зависит: tests/{multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::deal::Step;
use arb::core::types::*;
use arb::core::view::CoreEvent;
use arb::core::{Core, cash_sources, day_pair, drawdown_fact, drawdown_snap, ledger, reconcile};
use arb::settings::scope::Scope;
use multicur_money_common::{accepted, core, d, deal, group, keep, lost, pending, retrying, way};
use multicur_net_common::{BASE, Bot, ETHEREUM, big};
use serde_json::{Value, json};
use t533_common::{set, v};

fn same(name: &str, got: &[String]) {
    let got: String = got.iter().map(|l| l.clone() + "\n").collect();
    let path = format!("{}/tests/data/multicur_770/single/drawdown_{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var("MULTICUR_770_WRITE").is_ok() {
        println!("@@drawdown_{name}\n{got}@@");
        return;
    }
    let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    for (i, (a, b)) in got.lines().zip(was.lines()).enumerate() {
        assert_eq!(a, b, "{name}, строка {i}");
    }
    assert_eq!(got.lines().count(), was.lines().count(), "{name}");
}

/// Без отметок времени и дня.
fn calm(mut x: Value) -> String {
    fn strip(x: &mut Value) {
        match x {
            Value::Object(m) => {
                m.retain(|k, _| !matches!(k.as_str(), "at" | "day" | "date" | "seen_day" | "updated_at"));
                m.values_mut().for_each(strip);
            }
            // Оценка дня — пара (сумма, день).
            Value::Array(a) => {
                a.retain(|v| !v.as_str().is_some_and(|s| s.len() == 10 && s.as_bytes()[4] == b'-'));
                a.iter_mut().for_each(strip);
            }
            _ => {}
        }
    }
    strip(&mut x);
    x.to_string()
}

async fn journal(core: &Core, kind: &str) -> Vec<String> {
    let mut all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.sort_by_key(|e| e.id);
    all.into_iter().filter(|e| e.kind == kind).map(|e| format!("{:?} {:?} {}", e.level, e.venue, e.message)).collect()
}

fn run(name: &'static str, bot: Bot, new_base: bool, own: bool) {
    big(async move {
        let (core, purse) = core(&bot, &format!("770-draw-{name}"), new_base).await;
        let (chain, dex) = if own { (Some(bot.chain()), format!("{}_dex", bot.net)) } else { (None, "bsc_dex".to_string()) };
        let (dex, cur) = (dex.as_str(), bot.quote);
        let accounts = core.inner.deps.settings.accounts();
        let w = accounts.reserve_id().await.unwrap();
        accounts.add(&w, "стенд", &format!("wallet.{w}.key"), &format!("wallet:{w}"), "тест").await.unwrap();
        for row in ["bingx", "mexc"] {
            // Новая база: строка маппинга — «строка@площадка DEX сети» (решение 540).
            let row = if new_base { format!("{row}@{dex}") } else { row.to_string() };
            accounts.map_set(&row, Some(&w), "тест").await.unwrap();
        }
        for (k, x) in [("risk.drawdown_pct", json!("5")), ("risk.drawdown_max_usd", json!("30")), ("risk.max_daily_loss_total_usd", json!("1000")), ("ledger.reconcile_interval_s", json!(1)), ("ledger.reconcile_confirm_rounds", json!(100))] {
            set(&core, k, Scope::Global, x).await;
        }
        for id in ["bingx", "mexc", "bsc_dex", "ethereum_dex", "base_dex"] {
            set(&core, "alert.min_usdt", Scope::Venue(id.into()), json!("100")).await;
        }
        for (id, gas) in [("bsc_dex", "BNB"), ("ethereum_dex", "ETH"), ("base_dex", "ETH")] {
            set(&core, "dex.gas_ticker", Scope::Venue(id.into()), json!(gas)).await;
            set(&core, "risk.min_bnb_balance", Scope::Venue(id.into()), json!("0")).await;
            purse.put(id, gas, "5");
        }
        for (venue, free) in [("bingx", "1000"), ("mexc", "90.5"), (dex, "300")] {
            purse.put(venue, cur, free);
        }
        let dir = |from: &str, to: &str| way(chain.clone(), from, to);
        let pairs: Vec<String> = [("bingx", dex), (dex, "mexc"), ("bingx", "mexc"), ("mexc", dex)].iter().map(|(a, b)| day_pair::of_direction(&core, &dir(a, b))).collect();
        let mut out = vec![];
        let snaps = async |out: &mut Vec<String>, what: &str| {
            for p in &pairs {
                let pl = match drawdown_fact::place(&core, p) {
                    Ok(pl) => pl,
                    Err(e) => {
                        out.push(format!("{what}: {p} — {e}").replace(&w, "<кошелёк>"));
                        continue;
                    }
                };
                let (q, fact) = (drawdown_fact::quote(&core, &pl.venue), drawdown_fact::usdt(&core, &pl).await);
                out.push(format!("{what}: {p} {q:?} {fact:?}"));
                if let (Ok(q), Ok(fact)) = (q, fact) {
                    let s = drawdown_snap::apply(&core, p, &pl, &q, fact).await;
                    out.push(format!("{what}: слепок {}", calm(json!(s))).replace(&w, "<кошелёк>"));
                }
            }
        };
        let day = |out: &mut Vec<String>, what: &str| out.push(format!("{what}: день {}", calm(json!(core.control().day))).replace(&w, "<кошелёк>"));
        snaps(&mut out, "пусто").await;
        // Идущая, остановленная с частью денег на площадке покупки, возвраты в каждом состоянии, группа.
        let wallet = Some(DexAccountId(w.clone()));
        let mut moving = deal("a1", dir("bingx", dex), vec![]);
        (moving.step, moving.invested) = (Step::Transfer, d("250"));
        let mut stopped = deal("a2", dir("bingx", dex), vec![]);
        (stopped.step, stopped.invested, stopped.provisional_usd) = (Step::Halted, d("80"), Some(d("-7.5")));
        let mut back = deal("a3", dir("bingx", dex), vec![pending(dex, "bingx", "120", None)]);
        back.plan = json!({"costs": [{"stage": arb::core::costs_types::RETURN_STAGE, "asset": cur, "amount": "1.5", "usdt": "1.5", "kind": "withdraw_fee"}]});
        let far = deal("a4", dir(dex, "mexc"), vec![retrying("mexc", dex, "40", None)]);
        let mut gone = deal("a5", dir(dex, "bingx"), vec![lost("bingx", "60", None)]);
        gone.usdt_accepted = vec![accepted("a5", "bingx", "20", "60")];
        let mut wait = deal("a6", dir("bingx", "mexc"), vec![]);
        wait.group = Some(group("a6", "mexc", "33", None));
        let mut all = [moving, stopped, back, far, gone, wait];
        for x in &mut all {
            x.dex_account = wallet.clone();
        }
        keep(&core, &all).await;
        snaps(&mut out, "сделки").await;
        day(&mut out, "сделки");
        // Закрытие с итогом и остановка без цены.
        let mut closed = deal("b1", dir("bingx", dex), vec![]);
        (closed.step, closed.invested, closed.proceeds, closed.dex_account) = (Step::Selling, d("100"), d("93"), wallet.clone());
        ledger::finish(&core, &mut closed, Step::Closed, "составлено").await;
        day(&mut out, "закрыта");
        let mut halted = deal("b2", dir("bingx", "mexc"), vec![]);
        (halted.step, halted.invested, halted.qty, halted.at) = (Step::Selling, d("12"), d("3"), v("mexc"));
        ledger::finish(&core, &mut halted, Step::Halted, "составлено").await;
        day(&mut out, "остановлена");
        out.push(format!("оценка {:?}", halted.provisional_usd));
        snaps(&mut out, "после").await;
        // Сверка: балансы на экран, «мало денег» — на пересечение порога в обе стороны.
        let mut rx = core.subscribe();
        let task = tokio::spawn(reconcile::run(core.clone()));
        let mut round = async |out: &mut Vec<String>, what: &str| {
            for _ in 0..2 {
                loop {
                    if let Ok(CoreEvent::Balances(b)) = rx.recv().await {
                        out.push(format!("{what}: {}", calm(b)).replace(&w, "<кошелёк>"));
                        break;
                    }
                }
            }
        };
        round(&mut out, "сверка").await;
        purse.put("mexc", cur, "101");
        purse.put("bingx", cur, "99");
        round(&mut out, "сверка после смены остатков").await;
        task.abort();
        out.extend(journal(&core, "core.low_usdt").await.into_iter().map(|l| l.replace(&w, "<кошелёк>")));
        for s in cash_sources::all(&core, None).await {
            out.push(format!("источник {}", s.to_json()).replace(&w, "<кошелёк>"));
        }
        let b = core.wallet_balances_on(&v(dex), &w, None).await.map(|b| (b.gas, b.bnb, b.usdt, b.quote, b.error));
        out.push(format!("кошелёк {b:?}"));
        same(name, &out);
    });
}

#[test]
fn bsc() {
    run("bsc", ETHEREUM, false, false);
}

#[test]
fn ethereum() {
    run("ethereum", ETHEREUM, true, true);
}

#[test]
fn ethereum_on_old_db() {
    run("ethereum_old", ETHEREUM, false, true);
}

#[test]
fn base() {
    run("base", BASE, true, true);
}

#[test]
fn base_on_old_db() {
    run("base_old", BASE, false, true);
}
