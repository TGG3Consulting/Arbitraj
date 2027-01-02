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
use arb::core::sell_range::Rule;
use arb::core::{dust, ledger, relay_part, relay_target, sale_marks, sell, sell_for, sell_loop, sell_pair, sell_turn, sell_turn_fresh};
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
    desk_with(name, usdt, usdc, &[]).await
}

/// То же с настройками `more` (имя, площадка, значение): смена настройки пересобирает справочники, поэтому они — до монет и сетей.
async fn desk_with(name: &str, usdt: &[(&str, &str)], usdc: &[(&str, &str)], more: &[(&'static str, &str, serde_json::Value)]) -> Two {
    let t = two(&format!("pair-{name}"), rows(usdt), rows(usdc), "0.9990", QTY).await;
    for (key, val) in [("venue.bsc_network", json!("BEP20")), ("venue.book_stale_ms", json!(60_000))] {
        t.s.set(key, Some("bingx"), val).await;
    }
    t.s.set("usdt_return.mode", None, json!("per_trade")).await;
    for (key, at, val) in more {
        t.s.set(key, Some(*at).filter(|at| !at.is_empty()), val.clone()).await;
    }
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
    listing_of(t, pair(None), others)
}

/// То же; `own` — правила пары к USDT.
fn listing_of(t: &Two, own: SpotPairState, others: Vec<SpotPairState>) {
    let swap = |ticker: &str| SpotPairState { ticker: ticker.into(), step_size: d("0.001"), ..pair(None) };
    let pairs: Vec<_> = [own, swap("USDC"), swap("FDUSD")].into_iter().chain(others).collect();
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

/// Снимка валют у сделки нет, а у монеты на бирже есть пара к USDC, дороже, и замок снят: других пар для неё нет, кадр USDC не спрашивают ни разу, котировка та же, что под замком. Граница владельца:
/// нынешние боты перед ордером ничего лишнего не читают.
#[test]
fn deal_without_currencies_reads_no_other_pair() {
    alone(async {
        let t = desk("bare", &[("0.9960", "500000")], &[("1.9990", "500000")]).await;
        let listed = at_home("E1");
        let mut bare = listed.clone();
        bare.cash = None;
        let core = &t.s.core;
        assert_eq!(sell_pair::seconds(core, &listed, &BASE, false), vec![usdc()]);
        assert!(sell_pair::seconds(core, &bare, &BASE, false).is_empty() && relay_part::mark(core, &bare, false).is_none());
        looks(&t);
        let now = quote(&t, &bare, false).await.unwrap();
        let was = quote(&t, &bare, true).await.unwrap();
        assert_eq!((now.0, &now.1.cash, &now.1.raw), (was.0, &was.1.cash, &None));
        let got = (was.0, was.1.clone(), was.2);
        let same = sell_pair::better(core, &bare, &BASE, got, false);
        assert_eq!((same.0, same.1.cash), (was.0, was.1.cash));
        assert_eq!((looks(&t).1, *t.at.rests.lock().unwrap()), (0, 0));
        // У сделки со снимком её спросили бы.
        assert_eq!(told(quote(&t, &listed, false).await).0, usdc());
        assert!(looks(&t).1 > 0);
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
        assert!(order(&t, &mut x, ErrorCode::RateLimited).await.0.is_none());
        let (job, _) = order(&t, &mut x, ErrorCode::OrderRejected).await;
        assert!(!sale_marks::busy(&t.s.core, &v("bingx"), &asset()));
        looks(&t);
        assert_eq!(told(quote(&t, &x, false).await), (BASE, d("1004.9940")));
        assert_eq!(looks(&t).1, 0);
        let others = |x: &Deal| sell_pair::seconds(&t.s.core, x, &BASE, false);
        let again: Deal = serde_json::from_value(serde_json::to_value(&x).unwrap()).unwrap();
        assert_eq!((others(&x), others(&at_home("Z2")), others(&again)), (vec![], vec![usdc()], vec![usdc()]));
        // Продажа продолжается сама, без человека: новая котировка, один ордер, в своей паре, по цене её стакана.
        sell_loop::hop(job.unwrap()).await;
        assert_eq!(t.sent(&BASE), [(false, d(QTY), d("1.0060"), BASE)], "{:#?}", t.s.lines("Z1"));
        assert!(t.sent(&usdc()).is_empty() && looks(&t).0 > 0);
        assert_eq!(t.s.saved("Z1").step, Step::Closed);
    });
}

/// После отказа второй пары своя продаёт по тому же порогу, что и без неё: 995,004 за вложенные 1001 и расходы — убыток 2,40 %. Предел режима 20 % — продано; 1 % — ни одного ордера, решает человек.
#[test]
fn own_pair_keeps_its_threshold_after_the_refusal() {
    alone(async {
        for (max, sold) in [(20, true), (1, false)] {
            let t = desk_with(&format!("refused-loss-{max}"), &[("0.9960", "500000")], &[("0.9990", "500000")], &[("stuck.relay_max_loss_pct", "", json!(max))]).await;
            let mut x = at_home("Y1");
            let (job, _) = order(&t, &mut x, ErrorCode::OrderRejected).await;
            tokio::time::timeout(Duration::from_secs(20), sell_loop::hop(job.unwrap())).await.expect("круг не кончился");
            let lines = t.s.lines("Y1");
            assert_eq!((t.sent(&BASE).len(), t.sent(&usdc()).len()), (usize::from(sold), 0), "{max}: {lines:#?}");
            assert_eq!(alerts(&t).len(), usize::from(!sold), "{max}: {lines:#?}");
        }
    });
}

/// Отклонили и вторую пару, и свою: круга нет — прежний путь, к человеку, и он видит обе причины.
#[test]
fn both_pairs_refused_go_to_the_human() {
    alone(async {
        let t = desk("refused-both", &[("1.0060", "500000")], &[("1.0090", "500000")]).await;
        t.at.fail.lock().unwrap().insert("USDT".into(), [ErrorCode::OrderRejected].into());
        let mut x = at_home("X1");
        let (job, _) = order(&t, &mut x, ErrorCode::OrderRejected).await;
        tokio::time::timeout(Duration::from_secs(20), sell_loop::hop(job.unwrap())).await.expect("круг не кончился");
        assert_eq!((t.sent(&BASE).len(), t.sent(&usdc()).len()), (1, 0));
        let why = alerts(&t);
        assert_eq!(why.len(), 1, "{why:?}");
        assert!(why[0].contains("составлено: до отправки") && why[0].contains("отклонила ордер за USDC: составлено: отказ"), "{why:?}");
    });
}

/// Почему сделки ждут человека.
fn alerts(t: &Two) -> Vec<String> {
    t.s.core.inner.alerts.lock().unwrap().values().filter_map(|(a, _)| a.reason.clone()).collect()
}

/// Ордер по котировке со второй парой, который биржа отклонила этим кодом, — под своей отметкой, как у продажи. Возвращает: чем продолжить (None — прежний путь) и ошибку.
async fn order(t: &Two, x: &mut Deal, code: ErrorCode) -> (Option<sell_loop::Job>, OpError) {
    order_by(t, x, code, ("продажа", false)).await
}

/// То же; `by` — кто продаёт и часть ли это «Продать и перегнать».
async fn order_by(t: &Two, x: &mut Deal, code: ErrorCode, by: (&str, bool)) -> (Option<sell_loop::Job>, OpError) {
    let (_, q, _) = quote(t, x, false).await.unwrap();
    assert_eq!(q.raw.as_ref().unwrap().cash, usdc());
    sell_for::head_for(x, &q);
    ledger::save(&t.s.core, x).await;
    let mut e = OpError::from(&GatewayError::new(code, Some(v("bingx")), "составлено: отказ"));
    t.ends(x, Err(e.clone())).await;
    let other = sell_for::ended::<()>(x, &Err(e.clone()));
    assert_eq!((&other, &x.sale_for.pair), (&Some((v("bingx"), usdc())), &None), "ордера нет — пары в памяти нет");
    (sell_pair::refused(&t.s.core, x, other, &q, &mut e, None, by), e)
}

/// Продажа по котировке, как её ведёт sell.rs, но вторая пара видна: замок обменов — постоянная, и своим ходом туда бот ещё не придёт.
async fn sell(t: &Two, x: &Deal) {
    ledger::save(&t.s.core, x).await;
    let turn = sell_turn::take(&x.at, x.held_asset()).await;
    let (net, q, book) = quote(t, x, false).await.unwrap();
    sell::sell(&t.s.core, x.clone(), (q, book, turn, Some(net)), "выгодно", None, Rule::Entry, None).await;
}

/// Ордер, правила, цена заявки и запись продажи — второй пары; выручка в учёте — по K входа: 1009 × 0,9990 = 1007,991.
#[test]
fn order_goes_to_the_pair_of_the_quote() {
    alone(async {
        let t = desk("order", &[("1.0060", "500000")], &[("1.0090", "500000")]).await;
        sell(&t, &at_home("O1")).await;
        assert_eq!((t.sent(&usdc()), t.sent(&BASE)), (vec![(false, d(QTY), d("1.0090"), usdc())], vec![]), "{:#?}", t.s.lines("O1"));
        let x = t.s.saved("O1");
        assert_eq!((x.proceeds.normalize(), &x.sells[0].request.cash, &x.sale_for.pair), (d("1007.991"), &usdc(), &None));
    });
}

/// Запасной рыночный ордер (решение 268) включён, он один на площадку и остаётся своей паре. Своя одна и отклонена коридором цены — рыночный уходит в ней. Вторую отклонил коридор — ветки 268 нет
/// вовсе, сделка сразу продаётся в своей обычным лимитным, отметки «рыночный уже был» нет. Потом в коридор упёрлась и своя — рыночный ей доступен.
#[test]
fn market_order_is_kept_for_own_pair() {
    alone(async {
        let own = |market| (market, d(QTY), d("1.0060"), BASE);
        let other = || vec![(false, d(QTY), d("1.0090"), usdc())];
        for (id, usdc_price, no, to_second, to_own) in [
            ("K0", "1.0000", vec!["USDT"], vec![], vec![own(false), own(true)]),
            ("K1", "1.0090", vec!["USDC"], other(), vec![own(false)]),
            ("K2", "1.0090", vec!["USDC", "USDT"], other(), vec![own(false), own(true)]),
        ] {
            let t = desk_with(&format!("band-{id}"), &[("1.0060", "500000")], &[(usdc_price, "500000")], &[("sell.market_on_price_range", "bingx", json!(true))]).await;
            for cur in &no {
                t.at.fail.lock().unwrap().insert((*cur).into(), [ErrorCode::PriceOutOfRange].into());
            }
            // Потрачено 18: при вложенных 980 продажа за 1004,994 выгодна. Убыточной ветка 268 рыночного ордера не даёт никому — и проверять было бы нечего.
            let mut x = at_home(id);
            x.invested = d("980");
            sell(&t, &x).await;
            let (x, lines) = (t.s.saved(id), t.s.lines(id));
            assert_eq!((t.sent(&usdc()), t.sent(&BASE)), (to_second, to_own), "{id}: {lines:#?}");
            let band = lines.iter().filter(|x| x.contains("Биржа отклонила лимитный ордер продажи")).count();
            let by_own = usize::from(no.contains(&"USDT"));
            assert_eq!((band, x.range_market().len(), x.range_stuck().len()), (by_own, by_own, 0), "{id}: {lines:#?}");
        }
    });
}

/// Отказ второй пары — не повтор: предел повторов не задан (0), а «Продать» и часть «Продать и перегнать» всё равно продают в своей.
#[test]
fn refusal_of_the_other_pair_is_not_a_retry() {
    alone(async {
        for part in [false, true] {
            let t = desk_with(&format!("retry-{part}"), &[("1.0060", "500000")], &[("1.0090", "500000")], &[("stuck.unsent_retries_max", "", json!(0))]).await;
            let mut x = at_home("J1");
            let (job, _) = order_by(&t, &mut x, ErrorCode::OrderRejected, (sell::BUTTON, part)).await;
            tokio::time::timeout(Duration::from_secs(20), sell_loop::hop(job.unwrap())).await.expect("круг не кончился");
            assert_eq!((t.sent(&BASE).len(), t.sent(&usdc()).len(), alerts(&t).len()), (1, 0, 0), "{part}: {:#?}", t.s.lines("J1"));
            assert_eq!(t.s.saved("J1").unsent_retries, 0, "{part}");
        }
    });
}

/// Предел части поставлен по второй паре: 400 из 1000, своя вмещает 100 по дорогой цене. Под пределом с дроблением больше не сверяют — ордеру есть котировка на все 400.
#[test]
fn part_of_the_other_pair_has_a_quote() {
    alone(async {
        let t = desk("cap", &[("1.0200", "100")], &[("1.0000", "400")]).await;
        let x = at_home("G1");
        let part = relay_part::here_as(&t.s.core, &x, false).await.unwrap();
        assert_eq!(part.qty, d("400"));
        let cap = relay_part::Cap::of(&x, part.qty);
        let (_, q, _) = relay_part::scoped(Some(cap), relay_part::with_parts(quote(&t, &x, false))).await.unwrap();
        assert_eq!((q.raw.unwrap().cash, q.qty), (usdc(), d("400")));
        // И сам ордер — на них.
        let cap = relay_part::Cap::of(&x, part.qty);
        relay_part::scoped(Some(cap), sell(&t, &x)).await;
        assert_eq!(t.sent(&usdc()), vec![(false, d("400"), d("1.0000"), usdc())], "{:#?}", t.s.lines("G1"));
    });
}

/// Продали в своей паре, её нового кадра ещё нет, остаток ушёл во вторую: время продажи в своей остаётся, и следующая её дождётся.
#[test]
fn sale_in_the_other_pair_keeps_the_time_of_own() {
    alone(async {
        let t = desk("mark", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        t.at.frame.lock().unwrap().insert("USDT".into(), Utc::now());
        tokio::time::sleep(Duration::from_millis(5)).await;
        let x = at_home("T1");
        t.ends(&x, Err(OpError::from(&GatewayError::new(ErrorCode::OutcomeUnknown, Some(v("bingx")), "составлено: ответа нет")))).await;
        assert!(t.ended(&BASE).is_some());
        let mut turn = sell_turn::take(&x.at, x.held_asset()).await;
        let ask = || sell_pair::quote(&t.s.core, &x, BASE, false);
        let got = sell_turn_fresh::quote_with(&t.s.core, &x, &mut turn, sell_turn_fresh::Use::Sale, ask).await;
        assert_eq!(told(got).0, usdc());
        assert!(t.ended(&BASE).is_some(), "кадра своей пары никто не видел");
    });
}

/// Прежняя выручка уже ждёт вывода в одной из валют — вывод у неё и у остатка общий, 1. За USDT остаток 400 даст 403,2 − 0,4032 = 402,7968; за USDC — 404,2 − 0,4042 = 403,7958, после обмена 402,9483.
/// Без прежней выручки вывод платят обе: USDC выгоднее. 600 уже проданы за USDT — USDT дороги не добавит, а USDC добавит свою: 401,9483. Проданы за USDC — наоборот.
#[test]
fn way_home_is_shared_with_the_earlier_money() {
    alone(async {
        let t = desk("prior", &[("1.0080", "500000")], &[("1.0105", "500000")]).await;
        let sold = |x: &mut Deal, cash: Cash| {
            let mut r = x.buy.clone().unwrap();
            (r.request.venue, r.request.side, r.request.cash, r.request.qty) = (v("bingx"), Side::Sell, cash, d("600"));
            (r.filled_qty, r.avg_price, r.fees) = (d("600"), d("1"), vec![]);
            x.sells = vec![r];
        };
        let mut x = sold_there("Q1");
        x.qty = d("400");
        assert_eq!(told(quote(&t, &x, false).await).0, usdc());
        sold(&mut x, BASE);
        assert_eq!(told(quote(&t, &x, false).await).0, BASE);
        *t.at.second.0.bids.lock().unwrap() = rows(&[("1.0095", "500000")]);
        // 403,8 − 0,4038 = 403,3962, после обмена 402,5495: без прежней выручки — USDT.
        x.sells.clear();
        assert_eq!(told(quote(&t, &x, false).await).0, BASE);
        sold(&mut x, usdc());
        assert_eq!(told(quote(&t, &x, false).await).0, usdc());
    });
}

/// USDC домой едут только через обмен на кошельке DEX: его котировка спрашивает узел, поэтому перед ордером её нет.
async fn by_wallet(name: &str, usdt: &str, usdc: &str) -> Two {
    let more = [("dex.intermediate_tokens", "bsc_dex", json!([token().contract.unwrap().to_string()])), ("dex.intermediate_enabled", "bsc_dex", json!(true))];
    let t = desk_with(name, &[(usdt, "500000")], &[(usdc, "500000")], &more).await;
    let a = t.s.core.inner.deps.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "стенд", &format!("wallet.{id}.key"), &format!("wallet:{id}"), "тест").await.unwrap();
    a.map_set(&a.row_key("bingx", "bsc_dex"), Some(&id), "тест").await.unwrap();
    swap_bids(&t, None);
    t
}

/// Покупатели USDC за USDT на бирже: цена или никого.
fn swap_bids(t: &Two, bid: Option<&str>) {
    *t.at.bid.lock().unwrap() = bid.map(d);
    let bids = bid.map_or(vec![], |p| rows(&[(p, "1000000")]));
    let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
    let book = OrderBook { venue: v("bingx"), asset, bids, asks: rows(&[("0.9991", "1000000")]), exchange_time: None, received_at: Utc::now(), cash: BASE };
    t.s.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
}

/// Сколько раз спрашивали DEX.
fn dex_asked(t: &Two) -> usize {
    let n = |s: &shop::Shop| std::mem::take(&mut *s.0.quotes.lock().unwrap());
    std::mem::take(&mut *t.dex.asked.lock().unwrap()).len() + n(&t.dex.main) + n(&t.dex.second)
}

/// Домой — только через обмен на кошельке: вторая пара не берётся ни у обычной, ни у отдельной сделки группы, и DEX не спрашивают ни разу. Сам такой путь есть — кнопка человека его считает.
#[test]
fn way_over_the_wallet_is_not_asked_before_the_order() {
    alone(async {
        let t = by_wallet("wallet", "0.9960", "0.9990").await;
        let mut x = sold_there("H1");
        let known = arb::core::cash_return_way::estimate(&t.s.core, &x, &v("bingx"), (Some("USDC"), d("998")), None).await;
        assert!(matches!(known, Some(Ok(_))), "{known:?}");
        assert!(dex_asked(&t) > 0, "обмен на кошельке спрашивает DEX");
        for group in [false, true] {
            if group {
                let mut g = DealGroup::new("H1");
                g.left = true;
                x.group = Some(Box::new(g));
            }
            let got = quote(&t, &x, false).await;
            assert_eq!((told(got).0, dex_asked(&t)), (BASE, 0), "отдельная: {group}");
        }
        // Обмен есть и на бирже: вторую пару берут, и возврат отдельной сделки считают без кошелька.
        swap_bids(&t, Some("0.9989"));
        let got = quote(&t, &x, false).await.unwrap();
        assert_eq!(got.1.raw.as_ref().unwrap().cash, usdc());
        arb::core::manual_price::own_return(&t.s.core, &x, &got.1, got.1.qty, got.0).await.unwrap();
        assert_eq!(dex_asked(&t), 0);
    });
}

/// Своя пара — USDC, домой она едет только через кошелёк: её путь перед ордером не посчитать. Своя открыта — сравнить не с чем, берём её. Закрыта — продаём за USDT: 1003 − 1,003 = 1001,997 и вывод 1, итого
/// 1000,997; перегон второй раз, уже путём USDC, ничего не вычитает.
#[test]
fn way_is_not_taken_twice() {
    alone(async {
        let t = by_wallet("twice", "1.0030", "0.9960").await;
        let mut x = sold_there("D1");
        x.direction.sell_cash = usdc();
        x.cash.as_mut().unwrap().sell = "USDC".into();
        assert_eq!(told(quote(&t, &x, false).await).0, usdc());
        {
            let mut coins = t.s.core.inner.coins.write().unwrap();
            let mut all = coins.live.as_ref().clone();
            for p in all.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.venue == v("bingx")) {
                p.more[0].can_sell = false;
            }
            coins.live = Arc::new(all);
        }
        let (net, q, book) = quote(&t, &x, false).await.unwrap();
        let paid = relay_target::paid(&x, Some(&q));
        let back = relay_target::Back::of(&t.s.core, &x, [(&v("bsc_dex"), &asset())].into_iter(), paid.as_ref());
        assert_ne!(back, relay_target::Back::default());
        assert_eq!(back.here(&t.s.core, &x, Some(net), paid.as_ref()).await, Some(d("1000.997")));
        assert_eq!(told(Ok((net, q, book))), (BASE, d("1000.9970")));
        // Цель вмещает 500, и «здесь» — на столько же: 501,5 − 0,5015 − 1.
        *t.dex.main.0.bids.lock().unwrap() = rows(&[("1.0030", "500")]);
        // Единицы монеты подтверждает чтение контракта — в фоне, после первого вопроса.
        let dir = Direction { asset: asset(), buy_on: v("bingx"), sell_on: v("bsc_dex"), buy_cash: BASE, sell_cash: BASE };
        let (to, coin) = (v("bsc_dex"), asset());
        let ask = || relay_target::price_as(&t.s.core, &x, &to, &coin, None, (None, back, Some(net)), false);
        let _ = arb::core::settlement_unit::ratio(&t.s.core, &dir);
        let mut got = ask().await;
        for _ in 0..500 {
            if !got.0.as_ref().is_err_and(|e| e.contains("единиц")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
            got = ask().await;
        }
        let (r, at, went) = got;
        assert_eq!((at.map(|x| x.0), went.here), (Some(d("500")), Some(d("499.9985"))), "{r:?}");
    });
}

/// 992 из 1000 проданы по 1, осталось 8. Продали в паре, где минимум ордера 10:
/// - в своей, USDT: пыль, хотя USDC взяла бы и 5, — как у одной валюты;
/// - в USDC, а USDT берёт от 5 и вывод USDT — от 1: остаток продадут в ней, не пыль. 0,5 не возьмёт и она;
/// - то же, но вывод USDT — от 10: этим 8 домой пути нет — пыль, и у отдельной сделки группы тоже. Монета куплена здесь же — путь не нужен, продадут;
/// - то же, но продажа за USDT закрыта: меряют парой, где продали, — пыль;
/// - USDT берёт от 8, а 8 USDC — это 7,992 USDT: пыль;
/// - USDT берёт от 7,95, но стоит она 0,99, и 8 монет — 7,92: пыль.
#[test]
fn rest_is_dust_only_if_own_pair_does_not_take_it() {
    alone(async {
        for (name, left, cash, least_usdt, least_usdc, out, dust) in [
            ("own", "8", BASE, "10", "5", "1", "8"),
            ("cheaper", "8", usdc(), "7.95", "10", "1", "8"),
            ("other", "8", usdc(), "5", "10", "1", "0"),
            ("tiny", "0.5", usdc(), "5", "10", "1", "0.5"),
            ("no-way", "8", usdc(), "5", "10", "10", "8"),
            ("group", "8", usdc(), "5", "10", "10", "8"),
            ("home", "8", usdc(), "5", "10", "10", "0"),
            ("shut", "8", usdc(), "5", "10", "1", "8"),
            ("rate", "8", usdc(), "8", "10", "1", "8"),
        ] {
            let t = desk(&format!("dust-{name}"), &[(if name == "cheaper" { "0.9900" } else { "1.0000" }, "500000")], &[("1.0000", "500000")]).await;
            listing_of(&t, least(least_usdt), vec![SpotPairState { cash: usdc(), ..least(least_usdc) }]);
            withdraw_from(&t, "USDT", out);
            open(&t, name != "shut");
            let mut x = left_of(if name == "home" { at_home("U1") } else { sold_there("U1") }, left, cash.clone());
            if name == "group" {
                let mut g = DealGroup::new("U1");
                g.left = true;
                x.group = Some(Box::new(g));
            }
            dust::settle(&t.s.core, &mut x, &cash, d("1")).await;
            assert_eq!((x.dust, x.qty), (d(dust), d(left) - d(dust)), "{name}");
        }
    });
}

/// Правила пары с минимумом суммы ордера.
fn least(sum: &str) -> SpotPairState {
    SpotPairState { min_notional: Some(d(sum)), ..pair(None) }
}

/// Наименьший вывод этой валюты с bingx.
fn withdraw_from(t: &Two, ticker: &str, min: &str) {
    let mut nets = t.s.core.inner.networks.write().unwrap();
    let all = Arc::make_mut(nets.get_mut(&v("bingx")).unwrap());
    all.iter_mut().filter(|x| x.asset.ticker == ticker).for_each(|x| x.withdraw_min = Some(d(min)));
}

/// Из 1000 монет 992 уже проданы за `cash` по 1, осталось `left`.
fn left_of(mut x: Deal, left: &str, cash: Cash) -> Deal {
    let mut r = x.buy.clone().unwrap();
    (r.request.venue, r.request.side, r.request.cash, r.request.qty) = (v("bingx"), Side::Sell, cash, d("992"));
    (r.filled_qty, r.avg_price, r.fees) = (d("992"), d("1"), vec![]);
    (x.qty, x.proceeds, x.sells) = (d(left), d("992"), vec![r]);
    x
}

/// Ордер на 1000, а покупателей за USDT — на 992: остаток 8 мал паре USDT. Сделка закрыта, 992 едут домой, человека никто не зовёт — со списком валют и без него.
#[test]
fn small_rest_does_not_hold_the_return() {
    alone(async {
        for listed in [true, false] {
            let t = desk(&format!("tail-{listed}"), &[("1.0060", "500000")], &[("0.5000", "500000")]).await;
            listing_of(&t, least("10"), vec![SpotPairState { cash: usdc(), ..least("5") }]);
            let mut x = sold_there("V1");
            if !listed {
                x.cash = None;
            }
            ledger::save(&t.s.core, &x).await;
            t.at.main.0.replies.lock().unwrap().push_back(shop::Reply::Upto("992"));
            sell(&t, &x).await;
            let y = t.s.saved("V1");
            assert_eq!((y.step, y.dust, alerts(&t).len(), y.usdt_return.is_some()), (Step::Closed, d("8"), 0, true), "{listed}: {:#?}", t.s.lines("V1"));
        }
    });
}

/// Своя пара дороже, но 8 монет ей мало: котировка — сразу в другой. Хватает — в своей.
#[test]
fn own_pair_that_does_not_take_the_order_is_not_chosen() {
    alone(async {
        let t = desk("small", &[("1.5000", "500000")], &[("0.9990", "500000")]).await;
        let mut x = sold_there("V3");
        x.qty = d("8");
        for (min, cash) in [("12.01", usdc()), ("12", BASE)] {
            listing_of(&t, least(min), vec![SpotPairState { cash: usdc(), ..least("5") }]);
            assert_eq!(told(quote(&t, &x, false).await).0, cash, "{min}");
            // Частичная покупка спрашивает свою пару сама (partial.rs).
            let own = quote(&t, &x, true).await.unwrap();
            assert_eq!(told(Ok(sell_pair::better(&t.s.core, &x, &BASE, own, false))).0, cash, "{min}");
        }
        // Не берёт и другая — ответ прежний, своя.
        x.qty = d("3");
        listing_of(&t, least("10"), vec![SpotPairState { cash: usdc(), ..least("5") }]);
        assert_eq!(told(quote(&t, &x, false).await).0, BASE);
    });
}

/// Своя пара ордера не примет, а прошлую продажу за USDC её стакан ещё не показал: 8 монет при минимуме USDT 10; 400 монет, когда продажа за USDT закрыта. Новый кадр пришёл — ордер за USDC. Не пришёл —
/// «стакан устарел»: ни ордера, ни котировки своей, на которую биржа ответила бы отказом. Своя берёт — ответ сразу, без ожидания.
#[test]
fn rest_waits_for_the_new_book_of_the_other_pair() {
    alone(async {
        for (name, left, closed) in [("small", "8", false), ("closed", "400", true)] {
            for comes in [true, false] {
                let t = desk(&format!("wait-{name}-{comes}"), &[("1.0000", "500000")], &[("1.0000", "500000")]).await;
                listing_of(&t, least("10"), vec![SpotPairState { cash: usdc(), ..least("5") }]);
                open(&t, !closed);
                let mut x = at_home("N7");
                t.stop(&usdc());
                tokio::time::sleep(Duration::from_millis(5)).await;
                x.sale_for.pair = Some((v("bingx"), usdc()));
                t.ends(&x, Err(OpError::from(&GatewayError::new(ErrorCode::OutcomeUnknown, Some(v("bingx")), "составлено: ответа нет")))).await;
                assert!(t.ended(&usdc()).is_some(), "{name}");
                x.sale_for.pair = None;
                x.qty = d(left);
                let (core, at) = (t.s.core.clone(), t.at.clone());
                let feed = tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    if comes {
                        at.frame.lock().unwrap().insert("USDC".into(), Utc::now());
                    }
                    let _ = core.inner.coin_ticks.send(asset());
                });
                let began = std::time::Instant::now();
                let got = quote(&t, &x, false).await;
                feed.await.unwrap();
                let waited = began.elapsed();
                if comes {
                    assert_eq!(told(got).0, usdc(), "{name}");
                    assert!(waited >= Duration::from_millis(100) && waited < Duration::from_millis(WAIT_MS), "{waited:?}");
                    sell(&t, &x).await;
                    assert_eq!((t.sent(&usdc()).iter().map(|x| x.1).collect::<Vec<_>>(), t.sent(&BASE).len()), (vec![d(left)], 0), "{name}: {:#?}", t.s.lines("N7"));
                } else {
                    let e = got.err().unwrap();
                    assert!(e.code == Some(ErrorCode::StaleData) && e.message.contains("стакан другой ещё не показал"), "{name}: {e}");
                    assert!(waited >= Duration::from_millis(WAIT_MS), "{waited:?}");
                    assert!(t.sent(&usdc()).is_empty() && t.sent(&BASE).is_empty());
                    // Своя берёт всё — ждать нечего.
                    open(&t, true);
                    x.qty = d("400");
                    let began = std::time::Instant::now();
                    assert_eq!(told(quote(&t, &x, false).await).0, BASE);
                    assert!(began.elapsed() < Duration::from_millis(WAIT_MS / 2), "{:?}", began.elapsed());
                }
            }
        }
    });
}

/// От котировки остаётся одно число — её метку пути домой хранит область вокруг работы: выбрана другая пара — записала, своя — стёрла. Других пар нет или стоит замок — области нет.
#[test]
fn mark_of_the_quote_outlives_it() {
    alone(async {
        let t = desk("note", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        let x = sold_there("N1");
        assert!(relay_part::mark(&t.s.core, &x, true).is_none());
        let mark = relay_part::mark(&t.s.core, &x, false);
        assert!(mark.is_some());
        let (_, q, _) = relay_part::marking(&mark, Box::pin(quote(&t, &x, false))).await.unwrap();
        let home = q.raw.unwrap().home;
        assert!(home.is_some() && relay_part::noted(&mark) == home, "{home:?}");
        assert_eq!(relay_target::paid_as(&x, home), relay_target::paid(&x, quote(&t, &x, false).await.ok().map(|x| x.1).as_ref()));
        t.at.mute.lock().unwrap().insert("USDC".into(), Some(ErrorCode::StaleData));
        assert_eq!(told(relay_part::marking(&mark, Box::pin(quote(&t, &x, false))).await).0, BASE);
        assert_eq!(relay_part::noted(&mark), None);
    });
}

/// Отказ второй пары помнят до конца сделки, но новое нажатие кнопки его стирает: вторую пару снова берут.
#[test]
fn button_forgets_the_refusal_of_the_pair() {
    alone(async {
        let t = desk("press", &[("1.0060", "500000")], &[("1.0090", "500000")]).await;
        let mut x = at_home("B7");
        let _ = order(&t, &mut x, ErrorCode::OrderRejected).await;
        assert_eq!(told(quote(&t, &x, false).await).0, BASE);
        x.step = Step::Halted;
        ledger::save(&t.s.core, &x).await;
        let action = ManualAction::SellHalted { deal_id: "B7".into(), net: None };
        t.s.core.command(ManualCommand { action, source: CommandSource::Ui, by: Some("тест".into()), at: Utc::now() }).await.unwrap();
        for _ in 0..500 {
            if t.s.saved("B7").step == Step::Closed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut y = t.s.saved("B7");
        assert_eq!((y.step, t.sent(&BASE).len()), (Step::Closed, 1), "{:#?}", t.s.lines("B7"));
        (y.qty, y.sells) = (d(QTY), vec![]);
        assert_eq!(told(quote(&t, &y, false).await).0, usdc());
    });
}

/// Повтор ордера внутри одной продажи: вторая пара — по кадру из памяти; нет его — «устарел», по REST не спрашивают. Своей паре и под замком — прежний порядок.
#[test]
fn repeated_order_takes_the_other_pair_from_memory() {
    alone(async {
        let t = desk("again", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        ledger::save(&t.s.core, &at_home("R7")).await;
        let again = |cash: Cash, locked| sell_pair::again(&t.s.core, "R7", &v("bingx"), &cash, Side::Sell, locked);
        assert!(again(BASE, false).is_none() && again(usdc(), true).is_none());
        assert!(again(usdc(), false).unwrap().is_ok());
        t.at.mute.lock().unwrap().insert("USDC".into(), Some(ErrorCode::StaleData));
        let e = again(usdc(), false).unwrap().err().unwrap();
        assert_eq!((e.code, e.retry_safe(), *t.at.rests.lock().unwrap()), (Some(ErrorCode::StaleData), true, 0));
    });
}

/// Граница дешёвых уровней — с обменом домой: от цены второй пары остаётся не 0,999 (комиссия), а столько, чтобы вышло 995,9063 на 1000 монет. У своей пары — как была.
#[test]
fn level_of_the_other_pair_is_measured_after_the_swap() {
    alone(async {
        let t = desk("border", &[("0.9960", "500000")], &[("0.9990", "500000")]).await;
        let x = sold_there("L1");
        let (_, q, _) = quote(&t, &x, false).await.unwrap();
        assert_eq!((q.qty * q.avg_price * sell_pair::share(&t.s.core, &x, &q, d("0.999"))).round_dp(4), d("995.9063"));
        let (_, q, _) = quote(&t, &x, true).await.unwrap();
        assert_eq!(sell_pair::share(&t.s.core, &x, &q, d("0.999")), d("0.999"));
    });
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
        let parts = || relay_part::with_parts(quote(&t, &x, false));
        assert!(parts().await.err().unwrap().message.contains("глубины хватает на 600"));
        // «Продать» и режим ожидания частями не продают: вторая пара — целиком.
        assert_eq!(told(quote(&t, &x, false).await), (usdc(), d("995.9063")));
        let part = relay_part::here_as(&t.s.core, &x, false).await.unwrap();
        assert_eq!((part.qty, part.net), (d("600"), d("605.394")));
        *t.at.main.0.bids.lock().unwrap() = rows(&[("0.9900", "600")]);
        assert_eq!(told(parts().await), (usdc(), d("995.9063")));
        *t.at.main.0.bids.lock().unwrap() = rows(&[("1.0100", "999.5")]);
        assert_eq!(told(parts().await), (usdc(), d("995.9063")));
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

/// Замер добавки перед ордером (слова владельца: 1–2 мс), вручную: --ignored --nocapture, сборка выпуска. Ордер проходит весь стакан каждой пары; `busy` — память рынка и справочник монет в это время пишут другие потоки.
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
                                let mut coins = core.inner.coins.write().unwrap();
                                coins.live = coins.live.clone();
                                drop(coins);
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
