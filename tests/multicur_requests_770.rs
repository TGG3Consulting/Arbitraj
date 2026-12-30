//! Файл: tests/multicur_requests_770.rs
//! Что проверяет: решение 770, П4.4 — предпроверка и ордер в валюте пары: удержания вывода и свободное спрошены и сверены в валюте покупки, число
//! запросов — как у сделки в основной валюте; удержания, полученные в другой валюте, — отказ; нет K — отказ, а не «баланс не получен».
//! Проверка механизма, не запись: стенд двух пар tests/multicur_two_common, K = 0,5 — число человека, удержания СОСТАВЛЕНЫ.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard,multicur_two}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;
mod multicur_two_common;

use arb::core::costs::Calc;
use arb::core::precheck_balance::{self, Bal, Cand, Read};
use arb::core::precheck_fast::Opts;
use arb::core::{precheck, precheck_withdraw};
use arb::core::types::*;
use deod_661_common::{COIN, d, v};
use exec_range_common::alone;
use multicur_guard_common::way;
use multicur_two_common::{BASE, Two, until, usdc, ways};
use serde_json::json;

/// Предпроверка: одновременные запросы, баланс — перед расчётом.
fn fast(parallel: bool, balance: bool) -> Opts {
    Opts { parallel, balance: balance.then(Cand::default), ..Opts::default() }
}

async fn run(t: &Two, dir: &Direction, fast: Opts) -> Result<(Calc, Option<Bal>), String> {
    t.d1.till.money_asked.lock().unwrap().clear();
    Box::pin(precheck::run(t.core(), dir, false, fast, None)).await.map(|(c, _, bal)| (c, bal))
}

fn asked(t: &Two) -> Vec<String> {
    t.d1.till.money_asked.lock().unwrap().clone()
}

/// На бирже удержано `amount` монеты `asset`.
fn hold(t: &Two, asset: &str, amount: &str) {
    let item = HoldItem { asset: asset.into(), amount: d(amount), reason: "составлено".into() };
    *t.d1.till.hold.lock().unwrap() = Some(WithdrawHold::of(vec![item]));
}

const MODES: [(bool, bool); 4] = [(false, false), (false, true), (true, false), (true, true)];

/// План берёт 100 USDT (предел сделки) — это 200 USDC. Свободно 250 USDC: удержано 30 — хватает, 60 — нет. Сравнение с числом в валюте сети
/// (125 и 100) отказало бы и при 30, а суммы покупки 100 с сырыми 250 пропустило бы и 60.
#[test]
fn withdraw_hold_is_own_currency() {
    alone(async {
        let t = Two::new("req-hold").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        for (parallel, balance) in MODES {
            let what = format!("одновременно {parallel}, баланс перед расчётом {balance}");
            hold(&t, "USDC", "30");
            let (c, _) = run(&t, &dir, fast(parallel, balance)).await.unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(c.own_spend_max() > d("190") && c.own_spend_max() <= d("200"), "{what}: {}", c.own_spend_max());
            assert_eq!(c.own_spend_max() * d("0.5"), c.spend_max, "{what}");
            assert!(asked(&t).contains(&"удержания USDC".to_string()), "{what}: {:?}", asked(&t));
            hold(&t, "USDC", "60");
            let why = run(&t, &dir, fast(parallel, balance)).await.unwrap_err();
            assert!(why.contains("можно вывести 250 − 60 = 190 USDC меньше покупки"), "{what}: {why}");
            // Удержан USDT: по K это вдвое больше USDC.
            hold(&t, "USDT", "15");
            run(&t, &dir, fast(parallel, balance)).await.unwrap_or_else(|e| panic!("{what}: {e}"));
            hold(&t, "USDT", "30");
            let why = run(&t, &dir, fast(parallel, balance)).await.unwrap_err();
            assert!(why.contains("можно вывести 250 − 60 = 190 USDC меньше покупки"), "{what}: {why}");
        }
    });
}

/// Удержана монета: её цена в валюте сети делится на K валюты покупки.
#[test]
fn held_coin_is_valued_in_own_currency() {
    alone(async {
        let t = Two::new("req-coin").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let held = async |dir: Direction, free: &str| {
            hold(&t, COIN, "1000000");
            let why = run(&t, &dir, fast(false, false)).await.unwrap_err();
            let (_, tail) = why.split_once(&format!("можно вывести {free} − ")).unwrap_or_else(|| panic!("{why}"));
            d(tail.split(' ').next().unwrap())
        };
        let (own, base) = (held(ways(usdc(), BASE), "250").await, held(way(), "500").await);
        assert!(own > d("0") && (own - base * d("2")).abs() <= d("0.0002"), "{own} USDC и {base} USDT");
    });
}

/// Покупка за вторую валюту спрашивает у биржи то же и в том же порядке, что покупка за основную; удержания — о своей валюте.
#[test]
fn two_currencies_same_calls() {
    alone(async {
        let t = Two::new("req-calls").await;
        *t.d1.till.usdc.lock().unwrap() = d("1000");
        for (parallel, balance) in MODES {
            for held in [false, true] {
                *t.d1.till.hold.lock().unwrap() = None;
                let mut calls = vec![];
                for (dir, cur) in [(way(), "USDT"), (ways(usdc(), BASE), "USDC")] {
                    if held {
                        hold(&t, cur, "1");
                    }
                    run(&t, &dir, fast(parallel, balance)).await.unwrap();
                    let all = asked(&t);
                    assert_eq!(all.iter().filter(|x| **x == format!("удержания {cur}")).count(), 1, "{all:?}");
                    calls.push(all.iter().map(|x| x.replace(cur, "валюта")).collect::<Vec<_>>());
                }
                assert_eq!(calls[0], calls[1], "одновременно {parallel}, баланс {balance}, удержано {held}");
                assert_eq!(calls[0].len(), if balance || held { 2 } else { 1 }, "{calls:?}");
            }
        }
    });
}

/// Удержания спрошены в одной валюте, а план покупает за другую: чужие суммы не сравниваются — ни «пусто», ни число.
#[test]
fn foreign_hold_is_refused() {
    alone(async {
        let t = Two::new("req-foreign").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let (core, a) = (t.core(), v("bingx"));
        let (second, _) = run(&t, &ways(usdc(), BASE), fast(false, false)).await.unwrap();
        let (main, _) = run(&t, &way(), fast(false, false)).await.unwrap();
        for held in [false, true] {
            if held {
                hold(&t, "USDT", "1");
            }
            // Вне области покупки — основная валюта.
            let got = precheck_withdraw::fetch(core, &a, true).await.unwrap_or_else(|e| panic!("{e}"));
            let why = precheck_withdraw::settle(core, &a, got, &second, None).await.unwrap_err();
            assert!(why.contains("не в валюте покупки"), "{why}");
            let got = precheck_withdraw::fetch(core, &a, true).await.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(precheck_withdraw::settle(core, &a, got, &main, None).await, Ok(()));
        }
    });
}

/// Прочитанный баланс: в валюте сети — для расчёта, как у биржи — для ордера. Нет K — отказ с причиной, хотя биржа баланс отдала.
#[test]
fn free_is_known_in_both_currencies() {
    alone(async {
        let t = Two::new("req-free").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        let got = precheck_balance::read(t.core(), &dir, None).await.unwrap();
        assert_eq!(got, Read::Got { free: d("125"), quote: "USDT".into(), own: d("250") });
        let got = precheck_balance::read(t.core(), &way(), None).await.unwrap();
        assert_eq!(got, Read::Got { free: d("500"), quote: "USDT".into(), own: d("500") });
        t.d1.r.s.set("venue.quote_k", Some("bingx"), json!([])).await;
        let gone = || t.core().inner.cash_rates.all().get(&v("bingx")).is_none_or(|m| !m.contains_key("USDC"));
        until("K снят", gone).await;
        assert_eq!(precheck_balance::read(t.core(), &dir, None).await.unwrap_err(), "нет K для USDC на BingX");
    });
}
