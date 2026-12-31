//! Файл: tests/multicur_return_cash_770.rs
//! Что проверяет: решение 770, П6.2, часть 3 — возврат выручки по валютам: комиссия вычитается из той валюты, которой взята; две валюты одной биржи — две подписанные
//! части с извещением о каждой, и держатся обе; выручка, перешедшая от прежней сделки, едет со своей биржи; потолок повтора — деньги этой валюты; ожидание общего
//! возврата группы держит ту валюту, в которой продано.
//! Проверка механизма, не запись: суммы составлены. Обмена ещё нет (П6.4): не основную валюту бот сам не везёт — «не вернулись» с причиной.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_return_deal::own_cap;
use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts::{Spot, all, money};
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::proceeds_ledger::CashPart;
use arb::core::types::*;
use arb::core::{Core, ledger};
use arb::settings::scope::Scope;
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, two, way};
use multicur_net_common::{ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

/// Сделка стенда: куплено на `buy`, продано за `sums` (площадка, валюта пары, сумма, комиссия этой валютой). Закрывается, как после последней продажи.
async fn close(core: &Core, id: &str, buy: &str, sums: &[(&str, &str, &str, &str)], change: impl FnOnce(&mut Deal)) -> Deal {
    let last = sums.last().unwrap().0;
    let mut x = deal(id, way(Some(ETHEREUM.chain()), buy, last), vec![]);
    (x.step, x.at, x.invested) = (Step::Selling, v(last), d("1"));
    for (at, cur, sum, fee) in sums {
        let cash = if *cur == "USDT" { Cash::Base } else { Cash::Named((*cur).into()) };
        let fees: &[(&str, &str)] = if *fee == "0" { &[] } else { &[(*cur, *fee)] };
        let r = fill(at, &x.direction.asset, cash.clone(), Side::Sell, "1", sum, fees);
        arb::core::proceeds_ledger::add(core, &mut x, &v(at), &cash, d(sum)).await;
        x.sells.push(r);
    }
    change(&mut x);
    ledger::save(core, &x).await;
    ledger::finish(core, &mut x, Step::Closed, "продано").await;
    x
}

/// Части сделки: (биржа, номер, валюта, сумма).
fn rows(core: &Core, id: &str) -> Vec<(String, Option<u32>, String, Decimal)> {
    let x = core.deals().into_iter().find(|x| x.id == id).unwrap();
    all(&x).iter().map(|p| (p.spot().at.0, p.spot().no, p.cur().unwrap_or("-").to_string(), p.amount())).collect()
}

/// Ждёт, пока каждая часть не станет «не вернулись»: вывода на стенде нет.
async fn stopped(core: &Core, id: &str) {
    for _ in 0..400 {
        let x = core.deals().into_iter().find(|x| x.id == id).unwrap();
        if all(&x).iter().all(|p| matches!(p, UsdtReturn::NotReturned { .. })) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{:?}", rows(core, id));
}

async fn stand(name: &str) -> Core {
    let (core, _) = two(name).await;
    set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
    core
}

fn row(at: &str, no: Option<u32>, cur: &str, sum: &str) -> (String, Option<u32>, String, Decimal) {
    (at.into(), no, cur.into(), d(sum))
}

/// Продано X/USDC: возвращается выручка за вычетом комиссии в USDC, подписанная USDC; держится USDC, а не USDT.
#[test]
fn fee_is_taken_from_the_currency_of_the_sale() {
    big(async {
        let core = stand("770-cash-fee").await;
        close(&core, "a1", "bingx", &[("mexc", "USDC", "100", "0.1")], |_| {}).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDC", "99.9")]);
        for (cur, sum) in [("USDC", "99.9"), ("USDT", "0")] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
    });
}

/// Две валюты одной биржи — две части, обе держатся; человеку сказано о каждой с её суммой и валютой.
#[test]
fn two_currencies_are_two_parts() {
    big(async {
        let core = stand("770-cash-two").await;
        close(&core, "a1", "bingx", &[("mexc", "USDC", "40", "0.04"), ("mexc", "USDT", "60", "0.06")], |_| {}).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDT", "59.94"), row("mexc", Some(2), "USDC", "39.96")]);
        for (cur, sum) in [("USDC", "39.96"), ("USDT", "59.94")] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
        let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
        for text in ["39.96 USDC", "59.94 USDT"] {
            assert!(x.timeline.iter().any(|(_, t)| t.contains("не вернулись") && t.contains(text)), "{text}: {:?}", x.timeline);
        }
        // Потолок повтора и «Перегнать» — деньги своей валюты, а не обеих.
        let two = Spot { at: v("mexc"), no: Some(2) };
        assert_eq!((own_cap(&core, &x, &two, d("500")), own_cap(&core, &x, &v("mexc"), d("500"))), (d("39.96"), d("59.94")));
    });
}

/// 100 USDC лежат на MEXC от прежней сделки («Вернуть боту»), новая продала на BingX за 50: с BingX уходит 50, с MEXC — 100.
#[test]
fn carried_money_goes_from_its_own_exchange() {
    big(async {
        let core = stand("770-cash-carry").await;
        let carry = |x: &mut Deal| {
            x.cash_parts.push(CashPart { venue: v("mexc"), quote: "USDC".into(), raw: d("100"), ledger: d("50"), unpriced: Decimal::ZERO });
            x.proceeds += d("50");
        };
        close(&core, "a1", "ethereum_dex", &[("bingx", "USDC", "50", "0")], carry).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("bingx", None, "USDC", "50"), row("mexc", None, "USDC", "100")]);
    });
}

/// Проданное на площадке покупки уже дома; деньги той же валюты, которых в учёте выручки больше, чем продаж, не теряются и не удваиваются.
#[test]
fn money_is_counted_once() {
    big(async {
        let core = stand("770-cash-once").await;
        let x = close(&core, "a1", "bingx", &[("bingx", "USDT", "30", "0"), ("mexc", "USDC", "40", "0"), ("mexc", "USDC", "20", "1")], |_| {}).await;
        let got: Vec<_> = money(&x).unwrap().into_iter().map(|m| (m.at.0, m.cur, m.amount)).collect();
        assert_eq!(got, [("mexc".to_string(), "USDC".to_string(), d("59")), ("bingx".into(), "USDT".into(), d("30"))]);
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDC", "59")]);
    });
}

/// Сделка группы ждёт общего возврата: держится та валюта, в которой продано.
#[test]
fn waiting_group_holds_the_currency_of_the_sale() {
    big(async {
        let core = stand("770-cash-group").await;
        let x = close(&core, "a1", "bingx", &[("mexc", "USDC", "100", "0")], |x| x.group = Some(Box::new(DealGroup::new("G")))).await;
        let g = x.group.as_ref().unwrap();
        if let Some((from, sum)) = &g.wait {
            assert_eq!((from, *sum, g.cur.as_deref()), (&v("mexc"), d("100"), Some("USDC")));
        } else {
            // Последняя в группе — общий возврат уже начат, и он подписан.
            stopped(&core, "a1").await;
            assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDC", "100")]);
        }
    });
}
