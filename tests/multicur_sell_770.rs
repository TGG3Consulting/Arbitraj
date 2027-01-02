//! Файл: tests/multicur_sell_770.rs
//! Что проверяет: решение 770, П7.2, часть 1 — сделка продаёт на бирже за валюту СВОЕЙ пары: котировка, ордер, его цена и отметка ордера — одной пары, итог —
//! в валюте сети по курсам входа; после своей продажи ждут стакан этой же пары, а не любой; коридор кнопки человека — той же пары.
//! Проверка механизма, не запись: цены и K составлены, снимок валют ставит тест (tests/multicur_sell_common). Ожидаемые числа посчитаны от руки.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,multicur_sell}_common, arb::core.

mod deod_661_common;
mod multicur_sell_common;

use std::time::Duration;

use arb::core::deal::Deal;
use arb::core::op_error::OpError;
use arb::core::remeasure::{self, Guard};
use arb::core::types::*;
use arb::core::sell::sell_or_stuck;
use arb::core::{coin_account, credit_lock, deal_cash, ledger, manual_price, partial, sale_marks, sell_band, sell_band_cmd, sell_fresh, sell_here_ok, sell_split, sell_turn, trade_ops};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::events::SpotPairState;
use arb::gateway::rules::{Rule, RuleAction, RuleScope};
use arb::gateway::sell_band::SellBand;
use arb::settings::value::Scope;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use multicur_sell_common::*;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::oneshot;

const QTY: &str = "9000";

fn levels(rows: &[(&str, &str)]) -> shop::Bids {
    rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// USDT 0,0100; USDC 0,0202 при K 0,5 — это 0,0101 в валюте сети.
async fn desk(name: &str, coin: &str) -> Two {
    two(name, level("0.0100", "500000"), level("0.0202", "500000"), "0.5", coin).await
}

/// Сделка в плюсе в любой паре: вложено 70, потрачено 18, продаётся 9000.
fn gain(id: &str, sell: Cash) -> Deal {
    listed(deal(id, QTY, "70"), sell, "USDT", "0.5")
}

/// Ордер — в пару сделки, цена заявки — уровень её стакана; выручка и комиссия — в валюте сети.
#[test]
fn order_goes_to_own_pair() {
    alone(async {
        let t = desk("own-pair", QTY).await;
        t.sell(&gain("O1", usdc())).await;
        let lines = t.s.lines("O1");
        assert_eq!(t.sent(&usdc()), [(false, d(QTY), d("0.0202"), usdc())], "{lines:#?}");
        assert!(t.sent(&BASE).is_empty());
        assert!(lines.iter().any(|l| l.contains("средняя 0.0202 USDC, исполнимо") && l.contains("худшая цена ордера 0.0202 ")), "{lines:#?}");
        // 9000 × 0,0202 = 181,8 USDC × 0,5 = 90,9; комиссия 0,1 % = 0,0909 к прежним 18.
        let x = t.s.saved("O1");
        assert_eq!((x.proceeds, x.sells.len()), (d("90.9"), 1), "{lines:#?}");
        assert_eq!(x.spent, d("18.0909"), "{lines:#?}");
        // Без снимка валют — основная пара.
        let t = desk("own-pair-old", QTY).await;
        t.sell(&deal("O2", QTY, "70")).await;
        assert_eq!(t.sent(&BASE), [(false, d(QTY), d("0.0100"), BASE)]);
        assert!(t.sent(&usdc()).is_empty());
    });
}

/// Частичная покупка на bingx за USDC, на DEX цены нет: «продать на A» — и туда же уходит ордер. Один, в паре USDC: 9000 × 0,0202 × 0,5 = 90,9, комиссия 0,0909, вложено и потрачено 88 —
/// итог 2,8091. USDC уже дома: возврата нет.
#[test]
fn sell_back_goes_to_the_pair_of_the_buy() {
    alone(async {
        let t = desk("back", QTY).await;
        t.s.set("usdt_return.mode", None, json!("per_trade")).await;
        t.dex.no.lock().unwrap().extend(["USDC", "USDT"].map(|c| (c.to_string(), ErrorCode::NoRoute)));
        let mut x = gain("V1", BASE);
        (x.direction.buy_on, x.direction.sell_on, x.at, x.direction.buy_cash) = (v("bingx"), v("bsc_dex"), v("bingx"), usdc());
        x.buy.as_mut().unwrap().request.cash = usdc();
        let cash = x.cash.as_mut().unwrap();
        (cash.buy, cash.sell, cash.goes) = ("USDC".into(), "USDT".into(), Some(deal_cash::Goes::Route));
        ledger::save(&t.s.core, &x).await;
        assert_eq!(partial::choose(&t.s.core, &mut x).await, partial::Choice::SellBack(d("2.8091")), "{:#?}", x.timeline);
        arb::core::sell::market_guarded(&t.s.core, x, "частичная покупка: продать на A выгоднее", remeasure::PROFITABLE_OPEN).await;
        let (x, lines) = (t.s.saved("V1"), t.s.lines("V1"));
        assert_eq!(t.sent(&usdc()), [(false, d(QTY), d("0.0202"), usdc())], "{lines:#?}");
        assert!(t.sent(&BASE).is_empty());
        assert_eq!((x.proceeds, x.step, x.usdt_return.is_none(), *t.at.main.0.withdrawals.lock().unwrap()), (d("90.9"), arb::core::deal::Step::Closed, true, 0), "{lines:#?}");
    });
}

/// Случай Д6: сеть считает в USDC, биржа продаёт за USDT по 1,0100, K USDC 0,9990. Заявка — 1,0100, а не 1,0100 / 0,9990 = 1,01101; у сделки со снимком в
/// основной паре котировка — в валюте сети.
#[test]
fn d06_limit_is_1_0100() {
    alone(async {
        let t = two("d06", level("1.0100", "500000"), level("1.0100", "500000"), "0.9990", "1000").await;
        let x = listed(deal("D6", "1000", "900"), BASE, "USDC", "0.9990");
        ledger::save(&t.s.core, &x).await;
        // (1010 − 1,01) / 0,999 = 1010 USDC чистыми.
        let (net, q, book) = trade_ops::deal_quote(&t.s.core, &x).await.unwrap();
        assert_eq!((net.round_dp(8), q.avg_price.round_dp(5), q.own_price().get()), (d("1010"), d("1.01101"), d("1.01")));
        assert_eq!(book.unwrap().snap.own().unwrap().deepest(Side::Sell, d("1000")).unwrap().get(), d("1.01"));
        t.sell(&x).await;
        assert_eq!(t.sent(&BASE), [(false, d("1000"), d("1.0100"), BASE)], "{:#?}", t.s.lines("D6"));
        assert_eq!(t.s.saved("D6").proceeds.round_dp(8), (d("1010") / d("0.999")).round_dp(8));
    });
}

/// Правило шлюза «повторить один раз» для «ордер не исполнился».
async fn retry_once(t: &Two) {
    let rule = Rule {
        id: 0,
        event: ErrorCode::OrderNotFilled,
        condition: None,
        action: RuleAction::Retry { attempts: 1, pause_ms: 1 },
        scope: RuleScope::All,
        enabled: true,
    };
    arb::storage::rules::create(&t.s.core.inner.deps.db, rule, "тест").await.unwrap();
}

/// Часть сделки: нижняя цена заявки — уровень стакана своей пары, хвост — пыль. Верх ушёл, повтор видит 0,0180 — и всё равно просит 0,0244: нижняя цена части в
/// валюте сети (0,0122) отдала бы монету по 0,0180.
#[test]
fn split_order_price_is_own_level() {
    alone(async {
        let t = two("split", level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        retry_once(&t).await;
        t.at.second.0.replies.lock().unwrap().push_back(Reply::Empty);
        t.at.second.0.after_order.lock().unwrap().push_back(level("0.0180", "500000"));
        t.sell(&listed(deal("S1", Q, "960"), usdc(), "USDT", "0.5")).await;
        let part = (false, d("113485.35"), d("0.0244"), usdc());
        assert_eq!(t.sent(&usdc())[..2], [part.clone(), part], "{:#?}", t.s.lines("S1"));
        assert!(t.sent(&BASE).is_empty());
    });
}

/// Хвост 76,51 по 0,0132 USDC — 1,01 USDC, а в валюте сети 0,50. Минимум пары 1 USDC — не пыль: части нет, продаётся всё. Минимум 2 — пыль: часть уходит, хвост списан
/// по цене своей пары. Минимум пары к USDT в обоих случаях 1.
#[test]
fn tail_is_judged_by_the_rules_of_own_pair() {
    alone(async {
        for (n, min) in [("P1", "1"), ("P2", "2")] {
            let t = two(&format!("tail-{n}"), level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.0132", "500000")]), "0.5", Q).await;
            t.rules(Some(SpotPairState { min_notional: Some(d(min)), ..pair(None) }));
            t.sell(&listed(deal(n, Q, "960"), usdc(), "USDT", "0.5")).await;
            let lines = t.s.lines(n);
            if n == "P1" {
                assert_eq!(t.sent(&usdc())[0], (false, d(Q), d("0.0132"), usdc()), "{lines:#?}");
            } else {
                assert_eq!(t.sent(&usdc()), [(false, d("113485.35"), d("0.0244"), usdc())], "{lines:#?}");
                assert_eq!(t.s.saved(n).dust, d("76.51"), "{lines:#?}");
                assert!(lines.iter().any(|l| l.starts_with("Пыль 76.51: по стакану 1.01 USDC, по цене покупки 0.65 USDT")), "{lines:#?}");
            }
        }
    });
}

/// Предел суммы ордера 500 USDC у пары к USDC, у пары к USDT предела нет: 500 / 0,0244 = 20491,80 монет, а не 40983,60 (по цене в валюте сети) и не весь верх.
#[test]
fn part_is_limited_by_own_pair() {
    alone(async {
        let t = two("limit", level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        t.rules(Some(pair(Some("500"))));
        t.sell(&listed(deal("P3", Q, "960"), usdc(), "USDT", "0.5")).await;
        assert_eq!(t.sent(&usdc())[0], (false, d("20491.80"), d("0.0244"), usdc()), "{:#?}", t.s.lines("P3"));
        // Выручка части и оценка остального — в валюте сети: 20491,80 × 0,0122 и 92993,55 × 0,0122 за вычетом 0,1 %, вместе 1383,15. По цене пары остальное вышло бы вдвое больше.
        let x = listed(deal("P7", Q, "1500"), usdc(), "USDT", "0.5");
        let t = two("limit-sum", level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        t.rules(Some(pair(Some("500"))));
        let quote = trade_ops::deal_quote(&t.s.core, &x).await.unwrap();
        let sell_split::Cut::Part(lot) = sell_split::cut(&t.s.core, &x, &quote, sell_split::Way::Auto).await else { panic!("часть есть") };
        assert_eq!((lot.net.round_dp(2), lot.rest.round_dp(2)), (d("249.75"), d("1133.40")));
    });
}

/// Правил своей пары в памяти рынка нет: часть не отрезается, продаётся всё обычным путём — правила чужой пары не берутся.
#[test]
fn no_rules_of_own_pair_no_part() {
    alone(async {
        let t = two("no-rules", level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        t.rules(None);
        t.sell(&listed(deal("P4", Q, "960"), usdc(), "USDT", "0.5")).await;
        assert_eq!(t.sent(&usdc())[0], (false, d(Q), d("0.000252"), usdc()), "{:#?}", t.s.lines("P4"));
    });
}

/// Две соседние цены в валюте сети совпали (последний знак съело округление), а в паре разные: заявка — цена последней нужной строки, а не первой с тем же числом.
#[test]
fn equal_net_prices_keep_their_own_rows() {
    alone(async {
        let (a, b) = ("0.0244000000000000000000000004", "0.0244000000000000000000000003");
        assert_eq!(d(a) * d("0.5"), d(b) * d("0.5"));
        let t = two("equal", level("0.0122", "500000"), levels(&[(a, "100000"), (b, "13485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        t.sell(&listed(deal("P5", Q, "960"), usdc(), "USDT", "0.5")).await;
        assert_eq!(t.sent(&usdc()), [(false, d("113485.35"), d(b), usdc())], "{:#?}", t.s.lines("P5"));
    });
}

/// Номер первой строки дешевле границы — та, где остановился проход: пустая строка не считается, цена ровно на границе — годная.
#[test]
fn row_below_the_border_is_where_the_walk_stopped() {
    let rows = levels(&[("5", "10"), ("4", "0"), ("3", "10"), ("1", "0"), ("2", "10"), ("1.5", "10")]);
    for (qty, border, stop) in [("40", "3", Some(4)), ("40", "3.1", Some(2)), ("20", "3", None), ("40", "1", None)] {
        let (_, _, next) = sell_split::walk(&rows, d(qty), d(border));
        let row = next.and_then(|_| sell_split::below(&rows, d(border)));
        assert_eq!((row, next), (stop, stop.map(|i: usize| rows[i].price)), "{qty} до {border}");
    }
}

/// Сеть считает в USDC, биржа берёт комиссию в USDT: доля после комиссии 0,999, а не 1. Последняя монета по 0,7195 USDT — 0,72022 USDC, с комиссией 0,7195: ниже границы 0,72
/// (0,9 с запасом 20 %), это пыль; без комиссии строка осталась бы годной и продалась бы вся тысяча.
#[test]
fn fee_of_another_main_currency_is_counted() {
    alone(async {
        let t = two("fee", levels(&[("1.0100", "999"), ("0.7195", "500000")]), level("1.0100", "500000"), "0.9990", "1000").await;
        let x = listed(deal("P6", "1000", "900"), BASE, "USDC", "0.9990");
        let (_, q, _) = trade_ops::deal_quote(&t.s.core, &x).await.unwrap();
        // 999 × 1,01 + 0,7195 = 1009,7095 USDT минус 0,1 %.
        assert_eq!(manual_price::sold_cash(&t.s.core, &x, &q, d("1000")).unwrap(), (Some("USDT".into()), d("1008.6997905")));
        t.sell(&x).await;
        assert_eq!(t.sent(&BASE), [(false, d("999"), d("1.0100"), BASE)], "{:#?}", t.s.lines("P6"));
    });
}

/// Биржа отклонила заявку на всё по 0,0242 USDC, на новом стакане верх — 0,0244: он дороже отклонённой, и часть уходит. Сравнение цены части в валюте сети
/// (0,0122) с отклонённой в USDC сказало бы «дороже нечего».
#[test]
fn part_after_refusal_compares_own_prices() {
    alone(async {
        let t = two("refused", level("0.0122", "500000"), level("0.0242", "200000"), "0.5", Q).await;
        t.at.second.0.replies.lock().unwrap().push_back(Reply::Refuse("price"));
        t.at.second.0.after_order.lock().unwrap().push_back(levels(&[("0.0244", "82216.39"), ("0.000252", "500000")]));
        t.sell(&listed(deal("R1", Q, "960"), usdc(), "USDT", "0.5")).await;
        let want = [(false, d(Q), d("0.0242"), usdc()), (false, d("82216.39"), d("0.0244"), usdc())];
        assert_eq!(t.sent(&usdc()), want, "{:#?}", t.s.lines("R1"));
        assert!(t.sent(&BASE).is_empty());
    });
}

/// Отказ по цене, стакан прежний, хвоста нет: рыночный ордер — в той же паре.
#[test]
fn market_order_stays_in_own_pair() {
    alone(async {
        let t = desk("market", QTY).await;
        t.at.second.0.replies.lock().unwrap().push_back(Reply::Refuse("price"));
        t.sell(&gain("M1", usdc())).await;
        assert_eq!(t.sent(&usdc()), [(false, d(QTY), d("0.0202"), usdc()), (true, d(QTY), d("0.0202"), usdc())], "{:#?}", t.s.lines("M1"));
        assert!(t.sent(&BASE).is_empty());
    });
}

/// Нижняя цена повтора по самому полному стакану — в валюте пары. Продаётся 1000 по 0,011 чистыми 10,989 при вложенных 10: запас 0,989, на монету 0,000989;
/// предел 0,010011 в валюте сети — 0,020022 USDC по K входа 0,5. Нынешний K — 0,4: у сделки без K в снимке предел по нему, 0,0250275, как и её котировка.
#[test]
fn deep_floor_is_own_price() {
    alone(async {
        let t = desk("deep", QTY).await;
        t.k("0.4").await;
        let new = |id: &str| listed(deal(id, "1000", "10"), usdc(), "USDT", "0.5");
        for (x, want) in [(deal("F1", "1000", "10"), "0.010011"), (new("F2"), "0.020022"), (forgot(new("F3")), "0.0250275")] {
            let mut x = x;
            x.spent = Decimal::ZERO;
            let (_, q, _) = trade_ops::deal_quote(&t.s.core, &x).await.unwrap();
            let r = remeasure::of_at(&t.s.core, &x, d("10.989"), d("11"), Guard::Open(Decimal::ZERO)).await;
            assert_eq!(r.as_ref().unwrap().limit, Some(d("0.010011")), "до перевода — в валюте сети");
            let bound = deal_cash::floor_in_pair(&t.s.core, &x, &q, r).unwrap().unwrap();
            assert_eq!(bound.limit, Some(d(want)));
        }
    });
}

// ---------------------------------------------------------------- курс сделки

/// K в снимке сделки нет: при переводе сюда его у биржи не было.
fn forgot(mut x: Deal) -> Deal {
    x.cash.as_mut().unwrap().k.clear();
    x
}

/// K USDC на bingx, записанный в сделку.
fn kept(t: &Two, id: &str) -> Vec<Decimal> {
    let x = t.s.saved(id);
    x.cash.unwrap().k.iter().filter(|r| r.venue == v("bingx") && r.cur == "USDC").map(|r| r.k).collect()
}

/// Сделка судит и считает по K входа 0,5: чистыми 90,81 при нужных 88. По нынешнему 0,4 вышло бы 72,65 — ордера не было бы.
#[test]
fn entry_rate_decides_not_the_present_one() {
    alone(async {
        let t = desk("entry-rate", QTY).await;
        t.k("0.4").await;
        t.s.settled().await;
        t.sell(&gain("I1", usdc())).await;
        assert_eq!(t.sent(&usdc()).len(), 1, "{:#?}", t.s.lines("I1"));
        assert_eq!((t.s.saved("I1").proceeds, kept(&t, "I1")), (d("90.9"), vec![d("0.5")]));
    });
}

/// K нет ни в снимке, ни сейчас: ни предела, ни ордера — причина человеку.
#[test]
fn no_rate_no_order() {
    alone(async {
        let t = two("no-rate", level("0.0100", "500000"), level("0.0202", "500000"), "", QTY).await;
        let mut x = forgot(gain("K2", usdc()));
        x.spent = Decimal::ZERO;
        let r = remeasure::of_at(&t.s.core, &x, d("90"), d("90"), Guard::Open(Decimal::ZERO)).await;
        // Котировки у такой сделки не бывает; окажись она — границы нет, и ордер не уйдёт.
        let q = translated(&desk("no-rate-quote", QTY).await).await;
        let no = deal_cash::floor_in_pair(&t.s.core, &x, &q, r).unwrap_err();
        assert_eq!(no, "курсы сделки не записаны (USDC на BingX) — продайте вручную или заберите сделку");
        t.sell(&x).await;
        assert!(t.sent(&usdc()).is_empty() && t.sent(&BASE).is_empty());
        let lines = t.s.lines("K2");
        assert!(lines.iter().any(|l| l.contains("курсы сделки не записаны (USDC на BingX)")), "{lines:#?}");
    });
}

/// Котировка за USDC, которая своих курсов не помнит.
async fn translated(t: &Two) -> Quote {
    let (_, q, _) = trade_ops::deal_quote(&t.s.core, &gain("Y0", usdc())).await.unwrap();
    q.by(None)
}

/// Граница и цена порога уходят в запрос в валюте пары, поделённые на курс один раз. Вложено 70, потрачено 18, нужно 88; выручка 90,9, чистыми 90,8091. Наименьший выход —
/// 90,9 + 88 − 90,8091 = 88,0909, это 176,1818 USDC; запас 2,8091 на 9000 монет — предел 0,0101 − 0,000312… = 0,00978787…, это 0,0195757556 USDC.
#[test]
fn bounds_go_to_the_exchange_in_pair_currency() {
    alone(async {
        let t = desk("bounds", QTY).await;
        t.sell(&gain("Y1", usdc())).await;
        let r = t.at.second.0.orders.lock().unwrap()[0].0.remeasure.clone().expect("граница в запросе");
        assert_eq!((r.floor, r.limit.map(|p| p.round_dp(10))), (d("176.1818"), Some(d("0.0195757556"))));
        // Котировка курсов не помнит — граница по курсам сделки, а не без границы.
        let x = gain("Y2", usdc());
        let r = remeasure::of_at(&t.s.core, &x, d("90.8091"), d("90.9"), Guard::Open(Decimal::ZERO)).await;
        let bound = deal_cash::floor_in_pair(&t.s.core, &x, &translated(&t).await, r).unwrap().unwrap();
        assert_eq!(bound.floor, d("176.1818"));
    });
}

/// K сменился между котировкой и расчётом границы: делим на курс котировки, 0,5, — предел 0,020022, а не 0,0250275.
#[test]
fn bounds_use_the_rate_of_the_quote() {
    alone(async {
        let t = desk("bounds-rate", QTY).await;
        let mut x = forgot(listed(deal("Y3", "1000", "10"), usdc(), "USDT", "0.5"));
        x.spent = Decimal::ZERO;
        let (_, q, _) = trade_ops::deal_quote(&t.s.core, &x).await.unwrap();
        t.k("0.4").await;
        let r = remeasure::of_at(&t.s.core, &x, d("10.989"), d("11"), Guard::Open(Decimal::ZERO)).await;
        let bound = deal_cash::floor_in_pair(&t.s.core, &x, &q, r).unwrap().unwrap();
        assert_eq!(bound.limit, Some(d("0.020022")));
    });
}

/// K в снимке нет, а сейчас он 0,5: решение, запись и выручка — по нему, хотя потом он стал 0,4 (вышло бы 72,72): за время ордера (два входа в продажу — обычный и
/// «продажа здесь при итоге не ниже нуля») или ещё пока ждали стакан — тогда в памяти к ордеру уже не тот K, что в котировке.
#[test]
fn rate_of_the_quote_is_kept_before_the_order() {
    alone(async {
        for (n, here, early) in [("J1", false, false), ("J2", true, false), ("J3", false, true)] {
            let t = desk(&format!("quote-rate-{n}"), QTY).await;
            let x = forgot(gain(n, usdc()));
            ledger::save(&t.s.core, &x).await;
            let ((came, arrived), (go, wait)) = (oneshot::channel(), oneshot::channel());
            *if early { &t.at.look } else { &t.at.gate }.lock().unwrap() = Some((came, wait));
            let core = t.s.core.clone();
            let sale = tokio::spawn(async move {
                match here {
                    true => drop(sell_here_ok::try_sell(&core, x, "тест").await),
                    false => sell_or_stuck(&core, x).await,
                }
            });
            arrived.await.expect("ордер или стакан");
            t.k("0.4").await;
            go.send(()).unwrap();
            sale.await.unwrap();
            let x = t.s.saved(n);
            assert_eq!((x.proceeds, kept(&t, n)), (d("90.9"), vec![d("0.5")]), "{:#?}", t.s.lines(n));
            assert!(x.cash.unwrap().unpriced.is_zero() && x.cash_parts.iter().all(|p| p.unpriced.is_zero()));
        }
    });
}

/// Часть сделки: K 0,5 из котировки доезжает до записи и здесь. 113485,35 × 0,0244 × 0,5 = 1384,52; по нынешнему после ордера 0,4 вышло бы 1107,62.
#[test]
fn part_keeps_the_rate_of_the_quote() {
    alone(async {
        let t = two("part-rate", level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        let x = forgot(listed(deal("S2", Q, "960"), usdc(), "USDT", "0.5"));
        ledger::save(&t.s.core, &x).await;
        let ((came, arrived), (go, wait)) = (oneshot::channel(), oneshot::channel());
        *t.at.gate.lock().unwrap() = Some((came, wait));
        let core = t.s.core.clone();
        let sale = tokio::spawn(async move { sell_or_stuck(&core, x).await });
        arrived.await.expect("ордер");
        t.k("0.4").await;
        go.send(()).unwrap();
        sale.await.unwrap();
        assert_eq!(t.sent(&usdc()), [(false, d("113485.35"), d("0.0244"), usdc())], "{:#?}", t.s.lines("S2"));
        assert_eq!((t.s.saved("S2").proceeds.round_dp(2), kept(&t, "S2")), (d("1384.52"), vec![d("0.5")]));
    });
}

/// DEX продаёт за валюту возврата: запрос, его цена и наименьший выход — в ней, выручка — в валюте сети. Средняя 0,0202 USDC, допуск 1 % — 0,019998; нужно 88, это
/// 176 USDC. Повтор ждёт другую цену той же валюты.
#[test]
fn dex_sells_for_the_return_currency() {
    alone(async {
        let t = desk("dex-out", QTY).await;
        *t.s.dex.0.coin.lock().unwrap() = d(QTY);
        let x = on_dex(gain("D1", BASE));
        ledger::save(&t.s.core, &x).await;
        let new = async |was: &str| tokio::time::timeout(Duration::from_millis(100), sell_fresh::wait_new_worst(&t.s.core, &x, d(was))).await;
        assert!(new("0.019998").await.is_err(), "цена та же — повтор ждёт");
        assert_eq!(new("0.009999").await, Ok(true));
        t.sell(&x).await;
        assert!(t.dex.main.0.orders.lock().unwrap().is_empty());
        let req = t.dex.second.0.orders.lock().unwrap().first().expect("ордер за USDC").0.clone();
        let out = Cash::Token(Box::new(("USDC".into(), token().contract.unwrap())));
        let bound = req.remeasure.unwrap();
        assert_eq!((req.cash, req.worst_price.get(), bound.floor), (out, d("0.019998"), d("176")));
        assert_eq!(bound.limit, None, "цена порога — только лимитному ордеру биржи: запрос DEX прежний (решение 751)");
        assert_eq!(t.s.saved("D1").proceeds, d("90.9"), "{:#?}", t.s.lines("D1"));
    });
}

/// Остаток DEX после продажи за USDC: котировка даёт за него 0,0000005 USDC, а у токена 6 знаков — меньше единицы, пыль. У USDT 18 знаков — было бы не пылью.
#[test]
fn dex_dust_is_measured_in_the_paid_token() {
    alone(async {
        let t = desk("dex-dust", QTY).await;
        *t.s.dex.0.coin.lock().unwrap() = d(QTY);
        let hop = RouteHop { fee_mode: None, family: "pancakeswap_v2".into(), kind: PoolKind::V2, pool: PoolRef::Contract(asset().contract.unwrap()) };
        let leg = RouteLeg { share: d("1"), expected_out: d("0.0000005"), hops: vec![hop] };
        let route = DexRoute { mode: RouteMode::Direct, legs: vec![leg], block: 10, gas_units: 0, executable: true, exec_note: None };
        let tx = ChainTx { hash: alloy_primitives::B256::repeat_byte(9), nonce: 1, channels: vec![], method: SendMethod::Single, outcome: TxOutcome::Included, block: Some(10),
            gas_used: None, gas_bnb: None, tip_bnb: None, cancel_hash: None, cancel_gas_bnb: None, approve_gas_bnb: None, tip_hash: None, tip_gas_bnb: None };
        *t.dex.mined.lock().unwrap() = Some((route, tx));
        t.dex.second.0.replies.lock().unwrap().push_back(Reply::Upto("8999.5"));
        t.sell(&on_dex(gain("D2", BASE))).await;
        let lines = t.s.lines("D2");
        assert_eq!((t.s.saved("D2").dust, t.dex.second.0.orders.lock().unwrap().len()), (d("0.5"), 1), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("меньше минимальной единицы выходного токена")), "{lines:#?}");
    });
}

/// Сеть считает в USDC: оценка выручки в строке о рыночном ордере — с её именем. (1010 − 1,01) / 0,999 = 1010.
#[test]
fn estimate_text_names_the_net_currency() {
    alone(async {
        let t = two("estimate", level("1.0100", "500000"), level("1.0100", "500000"), "0.9990", "1000").await;
        t.at.main.0.replies.lock().unwrap().push_back(Reply::Refuse("price"));
        t.sell(&listed(deal("D4", "1000", "900"), BASE, "USDC", "0.9990")).await;
        let lines = t.s.lines("D4");
        assert!(lines.iter().any(|l| l.contains("оценка выручки 1010") && l.contains(" USDC (средняя 1.01101")), "{lines:#?}");
    });
}

/// Прежняя продажа — на бирже, которой в снимке нет: она была до снимка, в основной валюте. Отдельная сделка продаёт здесь за основную валюту — возврат считается, как до снимка:
/// вывод с bingx 1 и с poloniex 2. За USDC — отказ с причиной.
#[test]
fn sale_before_the_snapshot_does_not_block() {
    alone(async {
        let t = two("before", level("0.0100", "500000"), level("0.0202", "500000"), "0.5", LEFT).await;
        t.s.set("usdt_return.mode", None, json!("per_trade")).await;
        t.s.set("venue.bsc_network", Some("poloniex"), json!("BEP20")).await;
        t.s.settled().await;
        {
            let mut all = t.s.core.inner.networks.write().unwrap();
            for (x, fee) in [("bingx", "1"), ("poloniex", "2")] {
                let rows = std::sync::Arc::make_mut(all.get_mut(&v(x)).unwrap());
                let mut n = rows[0].clone();
                (n.asset.ticker, n.asset.contract, n.network) = ("USDT".into(), None, "BEP20".into());
                (n.withdraw_enabled, n.withdraw_fee, n.withdraw_fee_pct, n.withdraw_min, n.withdraw_max) = (true, Some(d(fee)), None, Some(d("5")), None);
                rows.push(n);
            }
        }
        let mut old = tail();
        old.sells[0].request.venue = v("poloniex");
        let value = async |sell: Cash, left: bool| {
            let mut x = listed(old.clone(), sell, "USDT", "0.5");
            let mut g = arb::core::deal_group::DealGroup::new("770-G0");
            g.left = left;
            x.group = Some(Box::new(g));
            arb::core::sell_turn_fresh::value(&t.s.core, &x).await.map(|x| x.0)
        };
        assert_eq!(value(BASE, false).await.unwrap() - value(BASE, true).await.unwrap(), d("3"));
        assert!(value(usdc(), true).await.unwrap_err().contains("валюта прежней продажи в сделке не записана"));
    });
}

// ---------------------------------------------------------------- стакан после своей продажи

/// Продажа за USDT не задерживает продажу за USDC: стаканы у пар разные. Следующая за USDT ждёт кадр USDT; за USDC — кадр USDC, хотя кадр USDT уже новый.
#[test]
fn sale_waits_for_its_own_pair() {
    alone(async {
        let t = desk("turns", "36000").await;
        let all: Vec<Deal> = [("T1", BASE), ("T2", usdc()), ("T3", BASE), ("T4", usdc())].into_iter().map(|(id, c)| gain(id, c)).collect();
        for x in &all {
            ledger::save(&t.s.core, x).await;
        }
        t.stop(&BASE);
        t.stop(&usdc());
        t.sell(&all[0]).await;
        assert!(t.ended(&BASE).is_some() && t.ended(&usdc()).is_none());
        assert_eq!(t.quoted(&all[1]).await, None, "USDC не ждёт");
        t.sell(&all[1]).await;
        assert_eq!(t.sent(&usdc()).len(), 1);
        let told = t.quoted(&all[2]).await.expect("кадра USDT после T1 не было");
        assert!(told.contains("DEOD к USDT на bingx не доказуемо новее прошлой продажи этой пары"), "{told}");
        // Кадр USDT новый — а USDC прежний.
        t.stop(&BASE);
        let told = t.quoted(&all[3]).await.expect("кадра USDC после T2 не было");
        assert!(told.contains("DEOD к USDC на bingx не доказуемо новее прошлой продажи этой пары"), "{told}");
        assert_eq!(t.warned().await.len(), 2);
    });
}

/// Свежий кадр своей пары приходит во время ожидания — продажа идёт по нему, без предупреждения, и время снято.
#[test]
fn fresh_frame_ends_the_wait() {
    alone(async {
        let t = desk("fresh", "18000").await;
        let (a, b) = (gain("W1", usdc()), gain("W2", usdc()));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.sell(&a).await;
        let (frame, core) = (t.at.frame.clone(), t.s.core.clone());
        let was = *t.at.second.0.quotes.lock().unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            frame.lock().unwrap().insert("USDC".into(), chrono::Utc::now());
            let _ = core.inner.coin_ticks.send(asset());
        });
        assert_eq!(t.quoted(&b).await, None);
        assert_eq!(*t.at.second.0.quotes.lock().unwrap() - was, 2, "старый кадр и новый");
        assert_eq!(t.ended(&usdc()), None);
    });
}

/// Тихая пара: кадра нет, срок вышел — первая продажа идёт по последней котировке, следующая попытка второй раз не ждёт.
#[test]
fn quiet_pair_is_waited_once() {
    alone(async {
        let t = desk("quiet", "18000").await;
        let (a, b) = (gain("Q1", usdc()), gain("Q2", usdc()));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.sell(&a).await;
        assert!(t.quoted(&b).await.is_some());
        assert_eq!(t.quoted(&b).await, None);
    });
}

/// Одна монета в двух сетях: на бирже остаток и стакан одни, поэтому и ждёт сделка другой сети.
#[test]
fn coin_of_another_network_waits_too() {
    alone(async {
        let t = desk("nets", "18000").await;
        let on = |id: &str, chain: &str, n: u8| {
            let mut x = gain(id, usdc());
            let a = Asset { chain: Some(ChainId(chain.into())), ticker: COIN.into(), contract: Some(alloy_primitives::Address::repeat_byte(n)) };
            coin_account::remember(&v("bingx"), a.chain.as_ref().unwrap(), a.contract.unwrap(), COIN);
            x.direction.asset = a;
            x
        };
        let (a, b) = (on("N1", "bsc", 0x71), on("N2", "base", 0x72));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.ends(&a, Err(unknown())).await;
        assert!(t.quoted(&b).await.is_some());
    });
}

fn unknown() -> OpError {
    OpError::from(&GatewayError::new(ErrorCode::OutcomeUnknown, Some(v("bingx")), "составлено: ответа нет"))
}

/// Время пишут исполнение, неизвестный исход и обрыв посреди ордера; отказ и ноль исполнения — нет.
#[test]
fn only_a_possible_sale_leaves_the_time() {
    alone(async {
        let t = desk("ends", "18000").await;
        let (a, b) = (gain("E1", usdc()), gain("E2", usdc()));
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.ends(&a, Err(OpError::from("составлено: отказ до отправки".to_string()))).await;
        assert_eq!(t.ended(&usdc()), None, "отказ");
        let mut none = a.buy.clone().unwrap();
        none.filled_qty = Decimal::ZERO;
        t.ends(&a, Ok(none.clone())).await;
        assert_eq!(t.ended(&usdc()), None, "исполнено 0");
        // Исполнение — по ответу площадки, а не по часам записи.
        let at = chrono::Utc::now() - chrono::Duration::milliseconds(700);
        t.ends(&a, Ok(TradeResult { filled_qty: d("1"), finished_at: at, ..none })).await;
        assert_eq!(t.ended(&usdc()), Some(at));
        t.ends(&a, Err(unknown())).await;
        assert!(t.ended(&usdc()).is_some_and(|x| x > at), "исход неизвестен");
        assert!(t.quoted(&b).await.is_some());
        assert_eq!(t.ended(&usdc()), None);
        // Обрыв: задачу с ордером сняли.
        t.stop(&usdc());
        let cut = tokio::time::timeout(Duration::from_millis(20), credit_lock::selling(&t.s.core, &a, std::future::pending())).await;
        assert!(cut.is_err());
        assert!(t.quoted(&b).await.is_some(), "после обрыва ждёт");
        assert_eq!(t.ended(&BASE), None);
    });
}

/// След очереди принадлежит сделкам без снимка: сделка со снимком его не ждёт и не снимает, а свою продажу в него пишет.
#[test]
fn queue_mark_of_others_is_left_alone() {
    alone(async {
        let t = desk("others", "36000").await;
        let old = [deal("L1", QTY, "70"), deal("L2", QTY, "70")];
        let new = [gain("L3", usdc()), gain("L4", usdc())];
        for x in old.iter().chain(&new) {
            ledger::save(&t.s.core, x).await;
        }
        let kept = async || sell_turn::take(&v("bingx"), &asset()).await.last().map(|l| l.deal.clone());
        t.stop(&BASE);
        t.stop(&usdc());
        t.sell(&old[0]).await;
        assert_eq!(t.quoted(&new[0]).await, None, "чужого не ждёт");
        assert_eq!(kept().await.as_deref(), Some("L1"), "и не снимает");
        let told = t.quoted(&old[1]).await.expect("сделка без снимка ждёт, как раньше");
        assert!(told.contains("котировка продажи DEOD на bingx не доказуемо новее продажи сделки L1 ("), "{told}");
        assert_eq!(kept().await, None);
        t.sell(&new[0]).await;
        assert_eq!(kept().await.as_deref(), Some("L3"), "своя продажа — в след");
    });
}

/// Сделка со снимком дождалась СВОЕЙ пары — по сроку и по свежему кадру: время пары снято, а чужой след очереди на месте.
#[test]
fn own_wait_leaves_the_mark_of_others() {
    alone(async {
        let t = desk("others-own", "27000").await;
        let (old, new) = (deal("L5", QTY, "70"), gain("L6", usdc()));
        ledger::save(&t.s.core, &old).await;
        ledger::save(&t.s.core, &new).await;
        let kept = async || sell_turn::take(&v("bingx"), &asset()).await.last().map(|l| l.deal.clone());
        t.sell(&old).await;
        for fresh in [false, true] {
            t.stop(&usdc());
            t.ends(&new, Err(unknown())).await;
            assert!(t.ended(&usdc()).is_some());
            if fresh {
                t.stop(&usdc());
            }
            assert_eq!(t.quoted(&new).await.is_none(), fresh, "свежий кадр: {fresh}");
            assert_eq!(t.ended(&usdc()), None, "своё время снято");
            assert_eq!(kept().await.as_deref(), Some("L5"), "чужой след на месте");
        }
    });
}

/// DEX — по прежнему следу очереди и у сделки со снимком: время пары там не пишется и не читается.
#[test]
fn dex_sale_keeps_the_queue_mark() {
    alone(async {
        let t = desk("dex", QTY).await;
        let (a, b) = (on_dex(gain("X1", BASE)), on_dex(gain("X2", BASE)));
        ledger::save(&t.s.core, &b).await;
        let mut sold = a.buy.clone().unwrap();
        (sold.request.deal_id, sold.request.venue) = (a.id.clone(), v("bsc_dex"));
        let turn = sell_turn::take(&a.at, a.held_asset()).await;
        t.ends(&a, Ok(sold.clone())).await;
        turn.done(&t.s.core, &a, None, &Ok(sold));
        for c in [BASE, Cash::Token(Box::new(("USDC".into(), token().contract.unwrap())))] {
            assert_eq!(sale_marks::ended(&t.s.core, &v("bsc_dex"), &asset(), &c), None);
        }
        let told = t.quoted(&b).await.expect("новее ли котировка, по ней не видно");
        assert!(told.contains("котировка продажи DEOD на bsc_dex не доказуемо новее продажи сделки X1 ("), "{told}");
        assert!(sell_turn::take(&b.at, b.held_asset()).await.last().is_none(), "след снят");
    });
}

/// Список валют убрали, а сделки со снимком идут: времени пар больше нет — вторая ждёт по следу очереди.
#[test]
fn removed_list_falls_back_to_the_queue_mark() {
    alone(async {
        let t = desk("list-off", "18000").await;
        let (a, b) = (gain("G1", usdc()), gain("G2", usdc()));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.s.core.inner.deps.settings.set("venue.quote_list", Scope::Venue("bingx".into()), None, "тест").await.unwrap();
        t.s.settled().await;
        t.stop(&usdc());
        t.sell(&a).await;
        assert_eq!(t.sent(&usdc()).len(), 1, "{:#?}", t.s.lines("G1"));
        assert_eq!(t.ended(&usdc()), None);
        let told = t.quoted(&b).await.expect("кадра после G1 не было");
        assert!(told.contains("не доказуемо новее продажи сделки G1 ("), "{told}");
    });
}

/// Бот без списка валют времени пар не пишет.
#[test]
fn bot_without_a_list_keeps_no_times() {
    alone(async {
        let s = stand("770-no-list", level("0.0100", "500000")).await;
        sell_or_stuck(&s.core, deal("Z1", QTY, "70")).await;
        assert_eq!(s.orders().len(), 1);
        assert!(s.core.inner.cash_rates.all().is_empty());
        assert_eq!(sale_marks::ended(&s.core, &v("bingx"), &asset(), &BASE), None);
    });
}

// ---------------------------------------------------------------- коридор цены у кнопок человека

fn band(min: &str) -> SellBand {
    SellBand { limit_min: Some(d(min)), note: "составлено".into(), ..SellBand::default() }
}

async fn press(t: &Two, x: &Deal) -> Result<(), String> {
    let origin = ManualAction::SellHalted { deal_id: x.id.clone(), net: None };
    sell_band::check(&t.s.core, &x.id, (&x.at, x.held_asset(), x.qty), &origin, Some(x)).await
}

/// Коридор и нужная цена — пары, за которую продаст сделка.
#[test]
fn button_checks_the_band_of_own_pair() {
    alone(async {
        let t = desk("band", QTY).await;
        let (old, new) = (deal("B1", QTY, "70"), gain("B2", usdc()));
        t.at.floor.lock().unwrap().insert("USDT".into(), band("0.0105"));
        assert_eq!(press(&t, &new).await, Ok(()), "коридор USDT ордеру за USDC не помеха");
        assert!(press(&t, &old).await.unwrap_err().contains("по цене до 0.01 не пройдёт — граница продажи 0.0105"));
        *t.at.floor.lock().unwrap() = [("USDC".to_string(), band("0.0205"))].into();
        assert_eq!(press(&t, &deal("B3", QTY, "70")).await, Ok(()));
        let told = press(&t, &gain("B4", usdc())).await.unwrap_err();
        assert!(told.contains("по цене до 0.0202 USDC не пройдёт — граница продажи 0.0205 USDC"), "{told}");
    });
}

async fn told(t: &Two, a: ManualAction) -> Result<String, String> {
    sell_band_cmd::command(&t.s.core, &a, "тест").await.unwrap()
}

fn shown(id: &str) -> Option<Decimal> {
    sell_band_cmd::tickets().into_iter().find(|x| x.key == id).map(|x| x.loss_pct)
}

/// «Продать по рынку»: сумма и цена — в валюте пары, убыток — в валюте сети. Пара сменилась между показом и «Да» — новый показ, ордера нет.
#[test]
fn market_button_counts_loss_in_net_currency() {
    alone(async {
        let t = desk("cmd", QTY).await;
        t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        t.s.set("manual.market_loss_slack_pp", None, json!("1")).await;
        *t.at.floor.lock().unwrap() = [("USDC".to_string(), band("0.0205")), ("USDT".to_string(), band("0.0105"))].into();
        // Нынешний K — 0,4: по нему вышло бы 45,28 %.
        t.k("0.4").await;
        let x = listed(deal("C1", QTY, "100"), usdc(), "USDT", "0.5");
        ledger::save(&t.s.core, &x).await;
        press(&t, &x).await.unwrap_err();
        let key = || x.id.clone();
        // 9000 × 0,0202 = 181,8 USDC — 90,9 в валюте сети: вложено 100 и потрачено 18, убыток 27,1 %.
        let ask = told(&t, ManualAction::SellBandMarket { key: key() }).await.unwrap();
        assert!(ask.contains("около 181.8000 USDC до комиссии (средняя 0.0202), убыток сделки 27.1"), "{ask}");
        assert_eq!(shown("C1"), Some(d("27.1")));
        // Нынешняя запись сделки — уже в основной паре: 9000 × 0,0100 = 90, убыток 28 %, в пределах допуска 1 — но это другой показ.
        {
            let mut all = t.s.core.inner.deals.lock().unwrap();
            let now = all.get_mut("C1").unwrap();
            now.direction.sell_cash = BASE;
            now.cash.as_mut().unwrap().sell = "USDT".into();
        }
        let again = told(&t, ManualAction::SellBandConfirm { key: key() }).await.unwrap_err();
        assert!(again.starts_with("Валюта продажи сменилась — показ заново.") && again.contains("около 90.0000 USDT"), "{again}");
        assert_eq!(shown("C1"), Some(d("28")));
        assert!(t.sent(&BASE).is_empty() && t.sent(&usdc()).is_empty());
    });
}

/// K нет ни в сделке, ни сейчас: процента не посчитать — причина и ни одного показа; «Лучшая цена» — цена пары, ей курс не нужен. K есть только сейчас — показ по
/// нему, как и котировка продажи: (88 − 90,9) / 70 = −4,14 %.
#[test]
fn market_button_takes_the_rates_of_the_quote() {
    alone(async {
        for (id, k) in [("K1", ""), ("K3", "0.5")] {
            let t = two(&format!("cmd-{id}"), level("0.0100", "500000"), level("0.0202", "500000"), k, QTY).await;
            t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
            *t.at.floor.lock().unwrap() = [("USDC".to_string(), band("0.0205"))].into();
            let x = forgot(gain(id, usdc()));
            ledger::save(&t.s.core, &x).await;
            press(&t, &x).await.unwrap_err();
            let best = told(&t, ManualAction::SellBandBest { key: id.into() }).await.unwrap();
            assert!(best.contains("лучший покупатель 0.0202 USDC; граница лимитной продажи 0.0205 USDC"), "{best}");
            let ask = told(&t, ManualAction::SellBandMarket { key: id.into() }).await;
            let quote = trade_ops::deal_quote(&t.s.core, &x).await;
            if k.is_empty() {
                let no = ask.unwrap_err();
                assert_eq!(no, "курсы сделки не записаны (USDC на BingX) — продайте вручную или заберите сделку");
                assert_eq!(quote.err().unwrap().message, no, "те же слова, что у котировки продажи");
                assert_eq!(shown(id), None);
            } else {
                assert!(ask.is_ok() && quote.is_ok());
                assert_eq!(shown(id), Some(d("-4.14")));
            }
        }
    });
}

/// Биржа показывает две строки стакана USDC: алерт человеку — о стакане пары сделки, а не о стакане USDT (он виден весь).
#[test]
fn unseen_depth_is_of_own_pair() {
    alone(async {
        let t = two("unseen", level("0.0080", "500000"), levels(&[("0.0160", "10000"), ("0.0140", "5000"), ("0.0120", "100000")]), "0.5", LEFT).await;
        t.at.main.0.deep.set(2, &[]);
        t.at.second.0.deep.set(2, &[]);
        // Цель перегона оценена и хуже: решает человек.
        t.s.sigma("bsc_dex").await;
        *t.s.dex.0.bids.lock().unwrap() = level("0.0001", "1000000");
        t.s.settled().await;
        let x = listed(deal("D3", LEFT, "250"), usdc(), "USDT", "0.5");
        ledger::save(&t.s.core, &x).await;
        arb::core::stuck::handle_as_is(&t.s.core, x, arb::core::stuck_reason::StuckReason::Unprofitable).await;
        let why: Vec<String> = t.s.core.inner.alerts.lock().unwrap().values().filter_map(|(a, _)| a.reason.clone()).collect();
        assert!(why.len() == 1 && why[0].contains("видно 15000 из 31345.47 DEOD, остальное неизвестно — убыток всей сделки не посчитать"), "{why:?}");
    });
}
