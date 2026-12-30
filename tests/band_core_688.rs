//! Файл: tests/band_core_688.rs
//! Что проверяет: решение 688 на живом ядре. Стенд DEOD (tests/deod_661_common): стаканы и текст отказа BingX — ЗАПИСЬ 23.12.2026,
//! ответы «исполнен / снят / нет ответа» составлены по формату контракта; площадка bingx ставит ордера через venues/band_sell.rs.
//! Phemex и Poloniex — проверка механизма, составлено по документации.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{deod_661_common,band_desk_688}.
mod band_desk_688;
mod deod_661_common;

use arb::core::deal::{Deal, Step};
use arb::core::manual_relay;
use arb::core::sell::{BUTTON, market, sell_or_stuck};
use arb::core::stuck_reason::StuckReason;
use band_desk_688::{desk, risk_desk};
use deod_661_common::shop::Reply;
use deod_661_common::*;
use rust_decimal::Decimal;
use serde_json::json;

const ID: &str = "688-DEOD";
const JUNK: &str = "0.000126";
const LIMIT: &str = "0.003025";
const TOP: &str = "82216.39";

type Order = (bool, Decimal, Decimal);

fn limit(qty: &str, price: &str) -> Order {
    (false, d(qty), d(price))
}

/// Продано, осталось и списано в пыль — вместе исходное количество.
fn whole(x: &Deal, qty: &str) {
    let sold: Decimal = x.sells.iter().map(|r| r.filled_qty).sum();
    assert_eq!(sold + x.qty + x.dust, d(qty), "{:#?}", x.timeline);
}

/// Рыночных ордеров нет.
fn no_market(s: &Stand) {
    assert!(s.orders().iter().all(|o| !o.0), "{:#?}\n{:#?}", s.orders(), s.saved(ID).timeline);
}

/// «Продать сейчас», DEOD: верх продан по пределу биржи, хвост — снова кнопкой, отказ, рыночный на хвост.
#[test]
fn the_button_sells_the_top_then_the_tail_by_market() {
    big(async {
        let s = desk(stand("688-now", frame(N67)).await, false).await;
        s.replies(&[Reply::Refuse("price"), Reply::Fill, Reply::Refuse("price"), Reply::Fill]);
        market(&s.core, deal(ID, Q, "960"), BUTTON).await;
        let (t, all) = (s.lines(ID), s.orders());
        assert_eq!(all[..3], [limit(Q, JUNK), limit(Q, LIMIT), limit(LEFT, JUNK)], "{t:#?}");
        assert_eq!((all.len(), all[3].0, all[3].1), (4, true, d(LEFT)), "{t:#?}");
        let x = s.saved(ID);
        assert_eq!((x.step, x.sells[0].filled_qty), (Step::Closed, d(TOP)), "{t:#?}");
        assert_eq!((x.sells[0].request.qty, x.sells[0].request.worst_price.get()), (d(Q), d(JUNK)), "запрос ядра — исходный");
        whole(&x, Q);
    });
}

/// У предела ничего не купили или «мало средств» — ядро получает первый отказ и ставит рыночный, как раньше (268).
#[test]
fn nothing_sold_at_the_limit_keeps_the_market_order() {
    big(async {
        for (name, second) in [("empty", Reply::Empty), ("short", Reply::Short)] {
            let s = desk(stand(&format!("688-{name}"), frame(N67)).await, false).await;
            s.replies(&[Reply::Refuse("price"), second, Reply::Fill]);
            market(&s.core, deal(ID, Q, "960"), BUTTON).await;
            let (t, all) = (s.lines(ID), s.orders());
            assert_eq!(all[..2], [limit(Q, JUNK), limit(Q, LIMIT)], "{name}: {t:#?}");
            assert_eq!((all.len(), all[2].0, all[2].1), (3, true, d(Q)), "{name}: {t:#?}");
        }
    });
}

/// Ответ на новый ордер потерян: ордеров ровно два, рыночного нет, сделка не закрыта.
#[test]
fn a_lost_reply_stops_everything() {
    big(async {
        let s = desk(stand("688-lost", frame(N67)).await, false).await;
        s.replies(&[Reply::Refuse("price"), Reply::Lost]);
        market(&s.core, deal(ID, Q, "960"), BUTTON).await;
        let t = s.lines(ID);
        assert_eq!(s.orders(), [limit(Q, JUNK), limit(Q, LIMIT)], "{t:#?}");
        let x = s.saved(ID);
        assert!(x.step != Step::Closed && x.sells.is_empty(), "{t:#?}");
        assert!(t.iter().any(|l| l.contains("отправлено 113561.86 по 0.003025")), "человек видит цену и количество: {t:#?}");
    });
}

/// Часть 661 отклонена, предел биржи ниже её цены: новая цена — по стакану, выше отклонённой, количество части прежнее.
#[test]
fn a_part_is_never_sold_below_its_price() {
    big(async {
        let s = stand("688-part", frame(N67)).await;
        s.units_known();
        let s = desk(s, false).await;
        s.replies(&[Reply::Refuse("price")]);
        manual_relay::run(&s.core, deal(ID, Q, "960")).await;
        let (t, all) = (s.lines(ID), s.orders());
        assert_eq!(all[0], limit(TOP, "0.0122"), "{t:#?}");
        assert!(all[1].1 == d(TOP) && all[1].2 > d("0.0122"), "{all:?}\n{t:#?}");
        no_market(&s);
        whole(&s.saved(ID), Q);
    });
}

/// Продажа без порога («Ожидание» истекло): верх продан сам, рыночного ордера нет.
#[test]
fn a_sale_without_a_threshold_sells_the_top() {
    big(async {
        let s = desk(stand("688-wait", frame(N67)).await, false).await;
        s.set("stuck.mode", None, json!("wait")).await;
        s.set("stuck.wait_ms", None, json!(30)).await;
        s.replies(&[Reply::Refuse("price"), Reply::Fill, Reply::Refuse("price")]);
        let x = deal(ID, Q, "960");
        arb::core::ledger::save(&s.core, &x).await;
        arb::core::stuck::handle_as_is(&s.core, x, StuckReason::Unprofitable).await;
        let (t, all, x) = (s.lines(ID), s.orders(), s.saved(ID));
        assert_eq!(all[..2], [limit(Q, JUNK), limit(Q, LIMIT)], "{t:#?}");
        assert_eq!(x.sells[0].filled_qty, d(TOP), "{t:#?}");
        no_market(&s);
        whole(&x, Q);
    });
}

/// Сделка в плюсе, хвост ниже своей цены покупки — в каждом режиме: верх продан, рыночного нет, учёт сходится.
#[test]
fn a_tail_below_its_cost_in_every_mode() {
    big(async {
        // Стакан составлен тестом: 40 000 и 20 000 дороже предела 0,003025, 40 000 дешевле; цена покупки 0,0027.
        let book = || [level("0.00309", "40000"), level("0.00303", "20000"), level("0.00269", "40000")].concat();
        for mode in ["wait", "loss_limit", "relay"] {
            let s = desk(stand(&format!("688-tail-{mode}"), book()).await, false).await;
            *s.bingx.0.coin.lock().unwrap() = d("100000");
            *s.dex.0.bids.lock().unwrap() = level("0.0001", "1000000");
            s.set("stuck.mode", None, json!(mode)).await;
            s.set("stuck.wait_ms", None, json!(30)).await;
            s.set("stuck.max_loss_pct", None, json!("5")).await;
            s.replies(&[Reply::Refuse("price")]);
            sell_or_stuck(&s.core, deal(ID, "100000", "270")).await;
            let (t, all, x) = (s.lines(ID), s.orders(), s.saved(ID));
            assert!(all.len() > 1 && all[1].1 == all[0].1 && all[1].2 > all[0].2, "{mode}: {all:?}\n{t:#?}");
            if mode != "relay" {
                assert_eq!(all[..2], [limit("100000", "0.00269"), limit("100000", LIMIT)], "{mode}: {t:#?}");
                assert_eq!(x.sells[0].filled_qty, d("60000"), "{mode}: {t:#?}");
            }
            no_market(&s);
            whole(&x, "100000");
        }
    });
}

/// Phemex: предел не поддаётся — человек, рыночного ордера нет, как и раньше.
#[test]
fn phemex_never_gets_a_market_order() {
    big(async {
        let s = desk(stand("688-phemex", frame(N67)).await, true).await;
        market(&s.core, deal(ID, Q, "960"), BUTTON).await;
        let (t, all) = (s.lines(ID), s.orders());
        // Предел стенда stuck.unsent_retries_max = 2: первый ордер и два новых, цена каждый раз выше.
        assert_eq!(all.len(), 3, "{all:?}\n{t:#?}");
        assert!(all.windows(2).all(|w| w[1].2 > w[0].2 && w[1].1 == w[0].1), "{all:?}");
        no_market(&s);
        assert_eq!((s.saved(ID).step, s.saved(ID).qty), (Step::WaitingHuman, d(Q)), "{t:#?}");
    });
}

/// «Балансы → Продать»: тот же ордер вне сделки — текст называет проданное и сколько просили.
#[test]
fn the_balance_sale_names_the_rest() {
    use arb::gateway::contract::Venue;
    big(async {
        let s = desk(stand("688-balance", frame(N67)).await, false).await;
        s.replies(&[Reply::Refuse("price")]);
        let gw = s.core.inner.deps.gw.get(&v("bingx")).await.unwrap();
        let mut req = deal(ID, Q, "960").buy.unwrap().request;
        (req.venue, req.side, req.worst_price) = (v("bingx"), arb::core::types::Side::Sell, arb::core::types::OwnPx::for_test(d(JUNK)));
        let r = Venue::trade(gw.as_ref(), req).await.unwrap();
        let text = arb::core::balance_sell_report::sold_text(&r, d(Q), "USDT", None);
        let hu = arb::notify::human::qty;
        assert!(text.contains(&format!("(исполнено {} из {})", hu(d(TOP)), hu(d(Q)))), "{text}");
    });
}

/// Bybit: ордер снят риск-пределом, дороже покупателей нет — ядро ведёт сделку ровно так же, как при обычном нулевом IOC (Ok, исполнено 0):
/// те же ордера, шаг, число повторов 182, строк хронологии и ошибок площадки подряд.
#[test]
fn a_risk_cut_order_is_an_ordinary_zero_fill_for_the_core() {
    big(async {
        let mut seen = vec![];
        for name in ["plain", "risk"] {
            let mut s = stand(&format!("688-zero-{name}"), level("0.0095", "500000")).await;
            if name == "risk" {
                s = risk_desk(s).await;
            }
            s.set("risk.max_errors_in_row", Some("bingx"), json!(3)).await;
            s.replies(&[Reply::Empty; 6]);
            sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
            let x = s.saved(ID);
            let errors = s.core.inner.risk.lock().unwrap().errors_in_row.get(&v("bingx")).copied();
            seen.push((s.orders(), x.step, x.unsent_retries, x.sells.len(), x.qty, x.timeline.len(), errors));
        }
        assert_eq!(seen[0], seen[1]);
        assert!(seen[0].0.len() > 1 && seen[0].2 > 0, "повтор 182 был: {seen:#?}");
        no_market_in(&seen[1].0);
    });
}

fn no_market_in(all: &[Order]) {
    assert!(all.iter().all(|o| !o.0), "{all:#?}");
}
