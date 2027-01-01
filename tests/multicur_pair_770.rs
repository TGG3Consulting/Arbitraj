//! Файл: tests/multicur_pair_770.rs
//! Что проверяет: решение 770, П7.2, часть 6 (Д11, Д12, О19) — монету на бирже продают в той паре, где останется больше: другую пару берут только из памяти, сразу и по её правилам; пути домой
//! сравнивают у обеих; сбой своей пары на час второй не открывает, закрытая пара — открывает; не вмещает своя — сверяют с дроблением. Пока стоит замок обменов, других пар нет.
//! Проверка механизма, не запись: цены и K составлены (tests/multicur_sell_common). Числа посчитаны от руки: 1000 монет, комиссия пары и обмена 0,1 %, K USDC 0,9990, обмен USDC → USDT по 0,9989.
//! Ордер во вторую пару — после замка (WIRING, П7.5); память пары — src/core/sell_for_tests.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,multicur_sell}_common, arb::core.

mod deod_661_common;
mod multicur_sell_common;

use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::Address;
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::Goes;
use arb::core::deal_group::DealGroup;
use arb::core::op_error::OpError;
use arb::core::registry::PairSide;
use arb::core::sell_for::Got;
use arb::core::types::*;
use arb::core::{ledger, relay_part, sale_marks, sell_for, sell_loop, sell_pair};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::events::{MarketEvent, SpotPairState};
use chrono::Utc;
use deod_661_common::*;
use multicur_sell_common::*;
use rust_decimal::Decimal;
use serde_json::json;

const QTY: &str = "1000";

fn rows(x: &[(&str, &str)]) -> Vec<PriceLevel> {
    x.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// Стаканы к USDT и к USDC; USDC биржа меняет на USDT по 0,9989; возврат — в каждой сделке, вывод USDT и USDC — по 1.
async fn desk(name: &str, usdt: &[(&str, &str)], usdc: &[(&str, &str)]) -> Two {
    let t = two(&format!("pair-{name}"), rows(usdt), rows(usdc), "0.9990", QTY).await;
    for (key, val) in [("venue.bsc_network", json!("BEP20")), ("venue.book_stale_ms", json!(60_000))] {
        t.s.set(key, Some("bingx"), val).await;
    }
    t.s.set("usdt_return.mode", None, json!("per_trade")).await;
    t.s.settled().await;
    let core = &t.s.core;
    // Адреса денег сети — не адрес монеты.
    let (second, usdt, usdc) = (Cash::Named("USDC".into()), Address::repeat_byte(0xdd), token().contract.unwrap());
    *core.inner.usdt.write().unwrap() = Ok(usdt);
    core.inner.cash_addr.write().unwrap().insert((None, "USDC".into()), usdc);
    {
        let mut nets = core.inner.networks.write().unwrap();
        let rows = Arc::make_mut(nets.get_mut(&v("bingx")).unwrap());
        let coin = rows[0].clone();
        for (ticker, contract) in [("USDT", usdt), ("USDC", usdc)] {
            let asset = Asset { chain: None, ticker: ticker.into(), contract: Some(contract) };
            rows.push(CoinNetworkInfo { asset, withdraw_fee: Some(d("1")), withdraw_min: Some(d("1")), updated_at: Utc::now(), ..coin.clone() });
        }
    }
    (*t.at.swap.lock().unwrap(), *t.at.bid.lock().unwrap()) = (Some(d("0.9991")), Some(d("0.9989")));
    listing(&t, vec![SpotPairState { cash: second, ..pair(None) }]);
    let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
    let book = OrderBook { venue: v("bingx"), asset, bids: rows(&[("0.9989", "1000000")]), asks: rows(&[("0.9991", "1000000")]), exchange_time: None, received_at: Utc::now(), cash: BASE };
    core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
    open(&t, true);
    t
}

/// Справочник bingx целиком — событие заменяет прежний: пара монеты к USDT, её же другие пары, пары обмена валют в USDT.
fn listing(t: &Two, others: Vec<SpotPairState>) {
    let swap = |ticker: &str| SpotPairState { ticker: ticker.into(), step_size: d("0.001"), ..pair(None) };
    let pairs: Vec<_> = [pair(None), swap("USDC"), swap("FDUSD")].into_iter().chain(others).collect();
    let tickers = vec![COIN.into(), "USDC".into(), "FDUSD".into()];
    t.s.core.inner.market.write().unwrap().apply(MarketEvent::SpotPairs { venue: v("bingx"), tickers, pairs, loaded_at: Utc::now(), cut: vec![] });
}

/// Вторая пара монеты на bingx открыта; `base` — берут ли её к основной.
fn open(t: &Two, base: bool) {
    let mut coins = t.s.core.inner.coins.write().unwrap();
    let mut all = coins.live.as_ref().clone();
    for p in all.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.venue == v("bingx")) {
        p.more = vec![PairSide { cash: usdc(), can_buy: true, can_sell: true, excluded: vec![] }];
        p.can_sell = base;
    }
    coins.live = Arc::new(all);
}

/// Монета осталась на бирже покупки: куплено за USDT, там же и деньги нужны.
fn at_home(id: &str) -> Deal {
    let mut x = sold_there(id);
    (x.direction.buy_on, x.direction.sell_on) = (v("bingx"), v("bsc_dex"));
    x
}

/// Куплено на DEX, продаётся на бирже: выручку ещё везти домой.
fn sold_there(id: &str) -> Deal {
    let mut x = listed(deal(id, QTY, "1001"), BASE, "USDT", "0.9990");
    x.cash.as_mut().unwrap().goes = Some(Goes::Straight);
    x
}

async fn quote(t: &Two, x: &Deal, locked: bool) -> Result<Got, OpError> {
    let ask = sell_pair::quote(&t.s.core, x, arb::core::deal_cash::planned(x), locked);
    tokio::time::timeout(Duration::from_secs(5), ask).await.expect("котировка ждёт")
}

/// В какой паре и сколько.
fn told(x: Result<Got, OpError>) -> (Cash, Decimal) {
    let (net, q, _) = x.unwrap();
    (q.raw.map_or(q.cash, |r| r.cash), net.round_dp(4))
}

fn looks(t: &Two) -> (usize, usize) {
    let n = |s: &shop::Shop| std::mem::take(&mut *s.0.quotes.lock().unwrap());
    (n(&t.at.main), n(&t.at.second))
}

/// Д11. За USDT 996 − 0,996 = 995,004. За USDC 999 − 0,999 = 998,001 USDC, их меняют на месте: 996,9032 − 0,9969 = 995,9063 — больше. По 0,9975 осталось бы 994,41 — своя. Под замком вторую не читают.
#[test]
fn best_pair_on_spot() {
    alone(async {
        let t = desk("best", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        assert_eq!(told(quote(&t, &at_home("B1"), false).await), (usdc(), d("995.9063")));
        looks(&t);
        assert_eq!(told(quote(&t, &at_home("B2"), true).await), (BASE, d("995.0040")));
        assert_eq!(looks(&t), (1, 0), "под замком");
        // Снимка валют нет — список биржи ни при чём.
        let old = deal("B3", QTY, "1001");
        assert_eq!(told(quote(&t, &old, false).await), (BASE, d("995.0040")));
        assert_eq!(looks(&t), (1, 0), "без снимка");
        *t.at.second.0.bids.lock().unwrap() = rows(&[("0.9975", "500000")]);
        assert_eq!(told(quote(&t, &at_home("B4"), false).await), (BASE, d("995.0040")));
    });
}

/// Выручку ещё везти: USDT — вывод 1; USDC — сначала обмен, потом тот же вывод 1. Наружу — за вычетом разницы путей, то есть только обмена: порог мерит свою пару до пути домой. У отдельной сделки
/// группы возврат вычитают потом: наружу — вся выручка, 998,001 × 0,9990.
#[test]
fn threshold_takes_the_difference_of_ways() {
    alone(async {
        let t = desk("ways", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        assert_eq!(told(quote(&t, &sold_there("W1"), false).await), (usdc(), d("995.9063")));
        let mut x = sold_there("W2");
        let mut g = DealGroup::new("W2");
        g.left = true;
        x.group = Some(Box::new(g));
        assert_eq!(told(quote(&t, &x, false).await), (usdc(), d("997.0030")));
        // Биржа USDC не берёт: пути домой нет — и пары нет.
        *t.at.bid.lock().unwrap() = None;
        assert_eq!(told(quote(&t, &sold_there("W3"), false).await), (BASE, d("995.0040")));
    });
}

/// Кадра второй пары нет, он старый или ответа надо ждать — продаём в своей сразу, и по REST стакан не просят.
#[test]
fn no_extra_rest_before_sale() {
    alone(async {
        let t = desk("rest", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        for no in [Some(ErrorCode::StaleData), Some(ErrorCode::RateLimited), None] {
            t.at.mute.lock().unwrap().insert("USDC".into(), no);
            let t0 = std::time::Instant::now();
            assert_eq!(told(quote(&t, &at_home("R1"), false).await), (BASE, d("995.0040")), "{no:?}");
            assert!(t0.elapsed() < Duration::from_secs(1), "{no:?}: ждали");
            assert_eq!(*t.at.rests.lock().unwrap(), 0, "{no:?}");
        }
    });
}

/// Кадр не новее нашей же продажи в этой паре её не показывает: второй пары нет, пока не придёт новый.
#[test]
fn stale_second_book_is_ignored() {
    alone(async {
        let t = desk("stale", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        let mut other = at_home("S0");
        other.direction.buy_cash = usdc();
        ledger::save(&t.s.core, &other).await;
        t.at.frame.lock().unwrap().insert("USDC".into(), Utc::now());
        tokio::time::sleep(Duration::from_millis(5)).await;
        t.ends(&other, Err(OpError::from(&GatewayError::new(ErrorCode::OutcomeUnknown, Some(v("bingx")), "составлено: ответа нет")))).await;
        assert!(t.ended(&usdc()).is_some());
        assert_eq!(told(quote(&t, &at_home("S1"), false).await).0, BASE);
        tokio::time::sleep(Duration::from_millis(5)).await;
        t.at.frame.lock().unwrap().insert("USDC".into(), Utc::now());
        assert_eq!(told(quote(&t, &at_home("S2"), false).await).0, usdc());
    });
}

/// Ордер не по правилам второй пары: меньше её минимума, больше предела количества или суммы — её нет. Правил её нет в памяти — тоже. Правила своей ни при чём.
#[test]
fn foreign_pair_minimum_is_not_used() {
    alone(async {
        let t = desk("rules", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        let set = |f: fn(&mut SpotPairState)| {
            let mut p = SpotPairState { cash: usdc(), ..pair(None) };
            f(&mut p);
            p
        };
        for (p, want) in [
            (Some(set(|p| p.min_notional = Some(d("2000")))), BASE),
            (Some(set(|p| p.min_qty = Some(d("1001")))), BASE),
            (Some(set(|p| p.max_qty = Some(d("999")))), BASE),
            (Some(set(|p| p.max_notional = Some(d("998")))), BASE),
            // Шаг 600: в ней ушло бы только 600 монет.
            (Some(set(|p| p.step_size = d("600"))), BASE),
            (None, BASE),
            (Some(set(|p| p.min_notional = Some(d("999")))), usdc()),
        ] {
            let why = format!("{p:?}");
            listing(&t, p.into_iter().collect());
            assert_eq!(told(quote(&t, &at_home("M1"), false).await).0, want, "{why}");
        }
    });
}

/// Своя пара — USDC, а USDT — валюта сети: 998,001 за USDT против 995,004 USDC. Котировка — в паре USDT, и ордер уйдёт в неё. Домой USDT едут за 1, те же 998,001 в USDC (999) — через обмен: 996,9032
/// и тот же вывод 1. Наружу — с разницей путей: 998,001 + 1,0978.
#[test]
fn other_pair_may_be_the_network_currency() {
    alone(async {
        let t = desk("net", &[("0.9990", "500000")], &[("0.9960", "500000")]).await;
        let mut x = sold_there("N1");
        x.direction.sell_cash = usdc();
        x.cash.as_mut().unwrap().sell = "USDC".into();
        let got = quote(&t, &x, false).await.unwrap();
        sell_for::head_for(&mut x, &got.1);
        assert_eq!(told(Ok(got)), (BASE, d("999.0988")));
        assert_eq!(arb::core::deal_cash::sold_at(&x), BASE);
        let got = quote(&t, &x, true).await.unwrap();
        sell_for::head_for(&mut x, &got.1);
        assert_eq!((told(Ok(got)).0, arb::core::deal_cash::sold_at(&x)), (usdc(), usdc()));
    });
}

/// Та же валюта под именем — та же пара: справочник назвал основную тикером, второй пары нет.
#[test]
fn main_currency_by_name_is_not_another_pair() {
    alone(async {
        let t = desk("named", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        let usdt = Cash::Named("USDT".into());
        {
            let mut coins = t.s.core.inner.coins.write().unwrap();
            let mut all = coins.live.as_ref().clone();
            for p in all.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.venue == v("bingx")) {
                p.more = vec![PairSide { cash: usdt.clone(), can_buy: true, can_sell: true, excluded: vec![] }];
            }
            coins.live = Arc::new(all);
        }
        assert!(sell_pair::seconds(&t.s.core, &at_home("E1"), &BASE, false).is_empty());
    });
}

/// Вторая пара дороже, но биржа отклонила в ней ордер: следующий — сразу в своей, и отклонённую больше не читают. Лимит запросов — не отказ: пара остаётся. Другая сделка с той же монетой и эта же,
/// поднятая из базы, об отказе не знают.
#[test]
fn pair_refused_by_the_exchange_is_left() {
    alone(async {
        let t = desk("refused", &[("1.0060", "500000")], &[("1.0090", "500000")]).await;
        let mut x = at_home("Z1");
        let got = quote(&t, &x, false).await.unwrap();
        assert!(!refuse(&mut x, got, ErrorCode::RateLimited));
        let got = quote(&t, &x, false).await.unwrap();
        assert_eq!(got.1.raw.as_ref().unwrap().cash, usdc());
        sell_for::head_for(&mut x, &got.1);
        // Ордер во второй паре кончился отказом под своей отметкой.
        t.ends(&x, Err(denied())).await;
        assert!(!sale_marks::busy(&t.s.core, &v("bingx"), &asset()));
        assert!(refuse(&mut x, got, ErrorCode::OrderRejected));
        looks(&t);
        assert_eq!(told(quote(&t, &x, false).await), (BASE, d("1004.9940")));
        assert_eq!(looks(&t).1, 0);
        let others = |x: &Deal| sell_pair::seconds(&t.s.core, x, &BASE, false);
        let again: Deal = serde_json::from_value(serde_json::to_value(&x).unwrap()).unwrap();
        assert_eq!((others(&x), others(&at_home("Z2")), others(&again)), (vec![], vec![usdc()], vec![usdc()]));
        // Продажа продолжается сама, без человека: новая котировка, один ордер, в своей паре, по цене её стакана.
        ledger::save(&t.s.core, &x).await;
        sell_loop::hop(sell_pair::without(&t.s.core, x, &denied(), "продажа", false)).await;
        assert_eq!(t.sent(&BASE), [(false, d(QTY), d("1.0060"), BASE)], "{:#?}", t.s.lines("Z1"));
        assert!(t.sent(&usdc()).is_empty() && looks(&t).0 > 0);
        assert_eq!(t.s.saved("Z1").step, Step::Closed);
    });
}

/// После отказа второй пары своя продаёт по прежнему порогу: 995,004 за вложенные 1001 и расходы — убыток 2,40 %, предел режима — 1 %: ордера нет.
#[test]
fn own_pair_keeps_its_threshold_after_the_refusal() {
    alone(async {
        let t = desk("refused-loss", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        t.s.set("stuck.relay_max_loss_pct", None, json!(1)).await;
        let mut x = at_home("Y1");
        let got = quote(&t, &x, false).await.unwrap();
        assert!(refuse(&mut x, got, ErrorCode::OrderRejected));
        ledger::save(&t.s.core, &x).await;
        let job = sell_loop::hop(sell_pair::without(&t.s.core, x, &denied(), "продажа", false));
        let _ = tokio::time::timeout(Duration::from_secs(2), job).await;
        assert!(t.sent(&BASE).is_empty() && t.sent(&usdc()).is_empty(), "{:#?}", t.s.lines("Y1"));
    });
}

/// Отклонили и вторую пару, и свою: круга нет — прежний путь, к человеку, и он видит обе причины.
#[test]
fn both_pairs_refused_go_to_the_human() {
    alone(async {
        let t = desk("refused-both", &[("1.0060", "500000")], &[("1.0090", "500000")]).await;
        t.at.fail.lock().unwrap().insert("USDT".into(), [ErrorCode::OrderRejected].into());
        let mut x = at_home("X1");
        let got = quote(&t, &x, false).await.unwrap();
        assert!(refuse(&mut x, got, ErrorCode::OrderRejected));
        ledger::save(&t.s.core, &x).await;
        let job = sell_loop::hop(sell_pair::without(&t.s.core, x, &denied(), "продажа", false));
        tokio::time::timeout(Duration::from_secs(20), job).await.expect("круг не кончился");
        assert_eq!((t.sent(&BASE).len(), t.sent(&usdc()).len()), (1, 0));
        let why: Vec<String> = t.s.core.inner.alerts.lock().unwrap().values().filter_map(|(a, _)| a.reason.clone()).collect();
        assert_eq!(why.len(), 1, "{why:?}");
        assert!(why[0].contains("составлено: до отправки") && why[0].contains("отклонила ордер за USDC: составлено: отказ"), "{why:?}");
    });
}

/// Отказ биржи на ордер.
fn denied() -> OpError {
    OpError::from(&GatewayError::new(ErrorCode::OrderRejected, Some(v("bingx")), "составлено: отказ"))
}

/// Ордер по котировке `got` кончился этим кодом. Возвращает: отклонена ли другая пара.
fn refuse(x: &mut Deal, got: Got, code: ErrorCode) -> bool {
    sell_for::head_for(x, &got.1);
    sell_for::refused(x, &got.1, &OpError { code: Some(code), ..denied() }, None)
}

/// Своя пара не ответила на час — лимит запросов: ответ прежний, вторую не читают.
#[test]
fn second_pair_is_not_a_fallback() {
    alone(async {
        let t = desk("fallback", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        looks(&t);
        t.at.mute.lock().unwrap().insert("USDT".into(), Some(ErrorCode::RateLimited));
        assert!(quote(&t, &at_home("F1"), false).await.is_err());
        assert_eq!(looks(&t).1, 0);
    });
}

/// Биржа закрыла продажу к USDT — ответит её стакан или нет, монету продают за USDC. То же, когда покупателей за USDT нет совсем.
#[test]
fn pair_closed_gives_way_to_second() {
    alone(async {
        let t = desk("closed", &[("1.5000", "500000")], &[("0.9990", "500000")]).await;
        open(&t, false);
        assert_eq!(told(quote(&t, &at_home("C1"), false).await), (usdc(), d("995.9063")));
        t.at.mute.lock().unwrap().insert("USDT".into(), Some(ErrorCode::RateLimited));
        assert_eq!(told(quote(&t, &at_home("C2"), false).await).0, usdc());
        t.at.mute.lock().unwrap().clear();
        open(&t, true);
        t.at.main.0.bids.lock().unwrap().clear();
        assert_eq!(told(quote(&t, &at_home("C3"), false).await).0, usdc());
    });
}

/// Своя пара вмещает 600 из 1000, вторая — всё. По 1,0100 частями выгоднее: 605,394 и 398,36 против 995,91 — отказ прежний, продаётся часть. По 0,9900 — нет: 593,406 и 398,36. Остатка в 0,5 монеты вторая
/// не возьмёт — минимум 1 — всё уходит в неё.
#[test]
fn own_part_and_the_rest_are_compared_with_the_whole() {
    alone(async {
        let t = desk("split", &[("1.0100", "600")], &[("0.9990", "500000")]).await;
        let x = at_home("P1");
        assert!(quote(&t, &x, false).await.err().unwrap().message.contains("глубины хватает на 600"));
        let part = relay_part::here_as(&t.s.core, &x, false).await.unwrap();
        assert_eq!((part.qty, part.net), (d("600"), d("605.394")));
        *t.at.main.0.bids.lock().unwrap() = rows(&[("0.9900", "600")]);
        assert_eq!(told(quote(&t, &x, false).await), (usdc(), d("995.9063")));
        *t.at.main.0.bids.lock().unwrap() = rows(&[("1.0100", "999.5")]);
        assert_eq!(told(quote(&t, &x, false).await), (usdc(), d("995.9063")));
    });
}

/// Д12. Ни одна пара не вмещает всё: 600 за USDT по 1,0080, 400 за USDC по 1,0095. Сначала — часть, которая даёт больше, 604,1952; остаток — другой парой целиком.
#[test]
fn rest_goes_to_the_other_pair() {
    alone(async {
        let t = desk("d12", &[("1.0080", "600")], &[("1.0095", "400")]).await;
        let mut x = at_home("D12");
        assert!(quote(&t, &x, false).await.is_err());
        let part = relay_part::here_as(&t.s.core, &x, false).await.unwrap();
        assert_eq!((part.qty, part.net), (d("600"), d("604.1952")));
        assert_eq!(relay_part::here_as(&t.s.core, &x, true).await.unwrap().qty, d("600"));
        x.qty = d("400");
        t.at.main.0.bids.lock().unwrap().clear();
        assert_eq!(told(quote(&t, &x, false).await).0, usdc());
        // Своя вмещает меньше второй: первой идёт вторая.
        x.qty = d("1000");
        *t.at.main.0.bids.lock().unwrap() = rows(&[("1.0080", "100")]);
        let part = relay_part::here_as(&t.s.core, &x, false).await.unwrap();
        assert_eq!(part.qty, d("400"));
    });
}

/// Кадр второй пары спрашивают на пути ордера, без ожидания: у каждой биржи он — копия стакана из памяти. Ждать может только Bitget (догрузка справочника пар), и под признаком «только память» не
/// ждёт и он.
#[test]
fn frame_of_every_exchange_is_memory() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/venues");
    let mut seen = 0;
    for x in std::fs::read_dir(dir).unwrap() {
        let path = x.unwrap().path().join("mod.rs");
        let name = path.parent().unwrap().file_name().unwrap().to_string_lossy().to_string();
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Some(at) = text.find("async fn quote_snapshot(") else { continue };
        let body = &text[at..];
        let body = &body[..body.find("\n    }\n").unwrap()];
        let waits = body.matches(".await").count();
        assert_eq!(waits, usize::from(name == "bitget"), "{name}: {body}");
        seen += 1;
    }
    assert!(seen >= 13, "{seen}");
    let text = std::fs::read_to_string(format!("{dir}/bitget/symbols.rs")).unwrap();
    assert!(text.contains("is_exec() && !crate::gateway::quote_stage::is_memory_only()"));
}

/// Замер добавки перед ордером (слова владельца: 1–2 мс), вручную: --ignored --nocapture, сборка выпуска. Ордер проходит весь стакан каждой пары; `busy` — память рынка в это время пишут другие потоки.
#[test]
#[ignore = "замер, запускается вручную: cargo test --release --test multicur_pair_770 -- --ignored --nocapture"]
fn bench_choice_of_the_pair() {
    alone(async {
        for (levels, pairs) in [(1000, 2), (1000, 3), (5000, 2), (5000, 3)] {
            let book = |top: i64| (0..levels).map(|i| PriceLevel { price: Decimal::new(top * 1000 - i, 7), qty: Decimal::ONE }).collect::<Vec<_>>();
            let t = desk(&format!("bench-{levels}-{pairs}"), &[], &[]).await;
            (*t.at.main.0.bids.lock().unwrap(), *t.at.second.0.bids.lock().unwrap()) = (book(9960), book(9990));
            let mut x = sold_there("T1");
            x.qty = Decimal::from(levels);
            if pairs == 3 {
                third(&t, &mut x);
            }
            let core = t.s.core.clone();
            for busy in [false, true] {
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let writers: Vec<_> = (0..if busy { 3 } else { 0 })
                    .map(|_| {
                        let (core, stop, mut b) = (core.clone(), stop.clone(), t.at.main.full(&asset(), Side::Sell).book);
                        b.venue = v("poloniex");
                        std::thread::spawn(move || {
                            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                                core.inner.market.write().unwrap().apply(MarketEvent::Book(b.clone()));
                                std::thread::sleep(Duration::from_micros(50));
                            }
                        })
                    })
                    .collect();
                let own = quote(&t, &x, true).await.unwrap();
                let (mut all, mut won) = (vec![], 0);
                for _ in 0..2000 {
                    let got = (own.0, own.1.clone(), own.2.clone());
                    let t0 = std::time::Instant::now();
                    let got = sell_pair::better(&core, &x, &BASE, got, false);
                    all.push(t0.elapsed());
                    won += usize::from(got.1.raw.is_some_and(|r| !r.cash.is_base()));
                }
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                writers.into_iter().for_each(|w| w.join().unwrap());
                all.sort();
                println!("замер: строк {levels}, пар {pairs}, память занята {busy}: p50 {:?}, p99 {:?}, худший {:?}, другая пара {won} из 2000", all[1000], all[1980], all[1999]);
            }
            // Своя пара вмещает половину: вдобавок считается дробление — часть в своей, остаток в другой.
            t.at.main.0.bids.lock().unwrap().truncate(levels as usize / 2);
            let mut all = vec![[Duration::ZERO; 2]; 2000];
            for x2 in &mut all {
                for (i, locked) in [true, false].into_iter().enumerate() {
                    let t0 = std::time::Instant::now();
                    let _ = std::hint::black_box(quote(&t, &x, locked).await);
                    x2[i] = t0.elapsed();
                }
            }
            let row = |i: usize| {
                let mut one: Vec<_> = all.iter().map(|x| x[i]).collect();
                one.sort();
                format!("p50 {:?}, p99 {:?}, худший {:?}", one[1000], one[1980], one[1999])
            };
            println!("замер: строк {levels}, пар {pairs}, своя на половину — вся котировка: под замком {}; с выбором {}", row(0), row(1));
            let old = deal("T2", QTY, "1001");
            let t0 = std::time::Instant::now();
            (0..1_000_000).for_each(|_| assert!(std::hint::black_box(sell_pair::seconds(&core, &old, &BASE, false)).is_empty()));
            println!("замер: сделка без списка валют — {:?} на вызов", t0.elapsed() / 1_000_000);
        }
    });
}

/// Третья пара монеты, к FDUSD: K, правила, обмен в USDT.
fn third(t: &Two, x: &mut Deal) {
    let cash = x.cash.as_mut().unwrap();
    let more = cash.k.iter().map(|r| arb::core::deal_cash::Rate { cur: "FDUSD".into(), ..r.clone() }).collect::<Vec<_>>();
    cash.k.extend(more);
    let named = Cash::Named("FDUSD".into());
    listing(t, [usdc(), named.clone()].map(|cash| SpotPairState { cash, ..pair(None) }).to_vec());
    let asset = Asset { chain: None, ticker: "FDUSD".into(), contract: None };
    let book = OrderBook { venue: v("bingx"), asset, bids: rows(&[("0.9989", "1000000")]), asks: rows(&[("0.9991", "1000000")]), exchange_time: None, received_at: Utc::now(), cash: BASE };
    t.s.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
    let mut coins = t.s.core.inner.coins.write().unwrap();
    let mut all = coins.live.as_ref().clone();
    for p in all.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.venue == v("bingx")) {
        p.more.push(PairSide { cash: named.clone(), can_buy: true, can_sell: true, excluded: vec![] });
    }
    coins.live = Arc::new(all);
}
