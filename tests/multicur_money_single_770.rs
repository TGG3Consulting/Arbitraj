//! Файл: tests/multicur_money_single_770.rs
//! Что делает: решение 770, П5.1 — у бота без списка валют деньги биржи прежние байт в байт: свободно для покупки, резерв возвратов и его
//! тексты, экран резерва, резерв вывода, бронь KuCoin в базе и запись учёта. BSC и Ethereum (USDT), Base (USDC), старая и новая база; возврат в
//! каждом состоянии, вывод принят, группа, остановленная покупка, чужой кошелёк. Снимки tests/data/multicur_770/single/money_*.txt сняты этим
//! же тестом на прежней сборке cced19760 (у held и held_except там ещё не было валюты).
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_money_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_return_hold::{held, held_except, spendable, suffix};
use arb::core::deal::Step;
use arb::core::precheck_balance::Read;
use arb::core::types::*;
use arb::core::{cash_holds, cash_return_hold_view, fund_book_core, limits, precheck_balance};
use arb::storage::cex_funds::Bucket;
use multicur_money_common::{accepted, core, d, deal, done, group, keep, lost, pending, retrying, way};
use multicur_net_common::{BASE, Bot, ETHEREUM, big};
use serde_json::json;
use rust_decimal::Decimal;
use t533_common::v;

/// Валюта одна: свободно в валюте пары — то же число, и в запись прежней сборки оно не входит.
fn one(free: Decimal, own: Decimal) -> Decimal {
    assert_eq!(free, own);
    free
}

/// Итог чтения баланса — видом прежней сборки.
fn read(x: Result<Read, String>) -> String {
    match x {
        Ok(Read::Got { free, quote, own }) => format!("Ok(Got {{ free: {}, quote: {quote:?} }})", one(free, own)),
        x => format!("{x:?}"),
    }
}

fn same(name: &str, got: &[String]) {
    let got: String = got.iter().map(|l| l.clone() + "\n").collect();
    let path = format!("{}/tests/data/multicur_770/single/money_{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var("MULTICUR_770_WRITE").is_ok() {
        println!("@@money_{name}\n{got}@@");
        return;
    }
    let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    for (i, (a, b)) in got.lines().zip(was.lines()).enumerate() {
        assert_eq!(a, b, "{name}, строка {i}");
    }
    assert_eq!(got.lines().count(), was.lines().count(), "{name}");
}

fn run(name: &'static str, bot: Bot, new_base: bool, own: bool) {
    big(async move {
        let (core, purse) = core(&bot, &format!("770-money-{name}"), new_base).await;
        let (chain, dex) = if own { (Some(bot.chain()), format!("{}_dex", bot.net)) } else { (None, "bsc_dex".to_string()) };
        let dex = dex.as_str();
        let (cur, w) = (bot.quote, DexAccountId("w".into()));
        let to = |from: &str, at: &str| way(chain.clone(), from, at);
        let mut out = vec![];
        for (venue, free) in [("bingx", "1000"), ("mexc", "500.5"), (dex, "300")] {
            purse.put(venue, cur, free);
        }
        let look = async |out: &mut Vec<String>, what: &str| {
            for (at, acc) in [("bingx", None), ("mexc", None), (dex, Some(&w)), (dex, None)] {
                let h = held(&core, &v(at), acc, cur);
                out.push(format!("{what}: {at} {acc:?} резерв {h:?}"));
                out.push(format!("{what}: без a2 {:?}; свободно {}{}", held_except(&core, &v(at), acc, cur, Some("a2")).amount, spendable(d("100"), &h), suffix(&h, cur)));
                let dir = to(at, "mexc");
                let free = limits::buy_free(&core, &dir, acc).await;
                out.push(format!("{what}: покупка {:?}", free.as_ref().map(|x| (&x.0, &x.1))));
                out.push(format!("{what}: предел {:?}", limits::buy_cap(&core, &dir, d("700"), acc).await.map(|x| (x.cap, one(x.free, x.own), x.quote))));
                out.push(format!("{what}: предпроверка {}", read(precheck_balance::read(&core, &dir, acc).await)));
                for t in [cur, "XCOIN"] {
                    let s = fund_book_core::withdraw_scope(&core, "a1u", &v(at), acc, t);
                    out.push(format!("{what}: вывод {t} — чей {} чужое {}", s.relay, s.reserved));
                }
            }
            for r in cash_return_hold_view::rows(&core) {
                out.push(format!("{what}: экран {}", serde_json::to_string(&r).unwrap()));
            }
            for (at, c) in [("bingx", cur), ("mexc", cur), ("mexc", "EUR")] {
                let b = Bucket { venue: at.into(), account: "1".into(), currency: c.into() };
                let read = core.inner.deps.db.ledger().read(move |x| Ok(cash_holds::read(x, &b, Some(&b.currency)).map(|h| (h.other, h.funding.len())))).await.unwrap();
                out.push(format!("{what}: бронь {at} {c} {read:?}"));
            }
        };
        look(&mut out, "пусто").await;
        // Возврат идёт, ждёт повтора, не вернулся, вернулся; вывод одной части принят.
        let mut a1 = deal("a1", to("bingx", "mexc"), vec![pending("mexc", "bingx", "100", None)]);
        a1.usdt_accepted = vec![accepted("a1", "mexc", "40", "100")];
        let a2 = deal("a2", to("bingx", dex), vec![retrying(dex, "bingx", "50.25", None), lost("mexc", "7", None)]);
        let a3 = deal("a3", to("mexc", "bingx"), vec![done("bingx", "mexc", "33")]);
        keep(&core, &[a1.clone(), a2, a3]).await;
        look(&mut out, "возвраты").await;
        // Группа, чужой кошелёк, остановленная с частью.
        let mut a4 = deal("a4", to("bingx", "mexc"), vec![]);
        a4.group = Some(group("a4", "mexc", "20", None));
        let mut a5 = deal("a5", to("bingx", dex), vec![pending(dex, "bingx", "11", None)]);
        a5.dex_account = Some(DexAccountId("other".into()));
        let mut a6 = deal("a6", to("bingx", "mexc"), vec![lost("mexc", "900", None)]);
        a6.step = Step::Halted;
        keep(&core, &[a4, a5, a6]).await;
        look(&mut out, "группа и остановка").await;
        // Остановленная покупка с исходным бюджетом: бронь держит его; без бюджета — отказ.
        let mut a7 = deal("a7", to("mexc", "bingx"), vec![]);
        (a7.step, a7.dex_account) = (Step::Halted, None);
        a7.plan = json!({"size": {"budget": "60"}, "cash_buy_origin": {"cap": "60", "owner": "ключ", "currency": cur}});
        keep(&core, &[a7.clone()]).await;
        look(&mut out, "остановленная покупка").await;
        a7.plan = json!({"size": {"budget": "60"}});
        keep(&core, &[a7]).await;
        look(&mut out, "покупка без записи бюджета").await;
        out.push(format!("запросов остатка {}", purse.asked()));
        let rows = core.inner.deps.db.ledger().read(|c| {
            let mut q = c.prepare("SELECT id, body FROM core_state WHERE kind='deal' ORDER BY id")?;
            q.query_map([], |r| Ok(format!("{} {}", r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()
        });
        for r in rows.await.unwrap() {
            // Времена записи — не о деньгах.
            let mut x: serde_json::Value = serde_json::from_str(r.split_once(' ').unwrap().1).unwrap();
            x.as_object_mut().unwrap().retain(|k, _| !["started_at", "updated_at", "timeline"].contains(&k.as_str()));
            out.push(format!("запись: {x}"));
        }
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
