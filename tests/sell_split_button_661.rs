//! Файл: tests/sell_split_button_661.rs
//! Что делает: решение 661 — кнопки человека на живом ядре (стенд tests/deod_661_common; ответы составлены по формату).
//! «Продать и перегнать» продаёт годный верх лимитным ордером, остаток и повторы — снова оценка площадок, рыночного по
//! мусору нет; «Продать сейчас» продаёт всё, но называет хвост в подтверждении и хронологии.
//! Кто вызывает: cargo test. От чего зависит: arb::core (manual_relay, sell, relay_part), tests/deod_661_common.
mod deod_661_common;

use arb::core::deal::Step;
use arb::core::manual_relay;
use arb::core::sell::{BUTTON, market};
use arb::gateway::errors::ErrorCode;
use arb::gateway::rules::{Rule, RuleAction, RuleScope};
use deod_661_common::shop::Reply;
use deod_661_common::*;
use rust_decimal::Decimal;

const ID: &str = "661-BUTTON";

fn top() -> (bool, Decimal, Decimal) {
    (false, d("82216.39"), d("0.0122"))
}

fn count(t: &[String], what: &str) -> usize {
    t.iter().filter(|l| l.contains(what)).count()
}

/// Стенд кнопки: единицы подтверждены (площадка покупки оценивается по 0,0078).
async fn ready(name: &str) -> Stand {
    let s = stand(name, frame(N67)).await;
    s.units_known();
    s
}

/// Часть здесь дороже перегона всего: сначала LIMIT на верх, потом снова оценка — остаток едет на bsc_dex.
#[test]
fn relay_button_sells_the_top_then_compares_again() {
    big(async {
        let s = ready("b-top").await;
        manual_relay::run(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders()[0], top(), "{t:#?}");
        assert!(count(&t, "здесь по частям: 82216.39") == 1, "{t:#?}");
        assert!(count(&t, "остаток 31345.47 — кнопка: снова оценка площадок") == 1, "{t:#?}");
        assert!(count(&t, "выбор — перегон на bsc_dex") == 1, "{t:#?}");
    });
}

/// Верх ушёл между оценкой и ордером — ордера на часть нет, снова оценка, выбран перегон.
#[test]
fn relay_button_places_nothing_when_the_top_is_gone() {
    big(async {
        let s = ready("b-gone").await;
        s.bingx.0.after_quote.lock().unwrap().push_back(level("0.000126", "500000"));
        manual_relay::run(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert!(count(&t, "хорошие уровни стакана ушли — ордера нет") == 1, "{t:#?}");
        assert!(count(&t, "выбор — перегон на bsc_dex") == 1, "{t:#?}");
        assert!(!s.orders().contains(&top()), "{t:#?}");
    });
}

/// НБ4: часть отклонена по цене, верх ушёл — рыночного ордера нет, снова оценка площадок.
#[test]
fn relay_button_never_markets_into_the_junk() {
    big(async {
        let s = ready("b-refused").await;
        s.replies(&[Reply::Refuse("price")]);
        s.bingx.0.after_order.lock().unwrap().push_back(level("0.000126", "500000"));
        manual_relay::run(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders()[0], top(), "{t:#?}");
        assert!(s.orders().iter().all(|o| !o.0), "{t:#?}");
        assert!(count(&t, "продать дороже нечего") == 1, "{t:#?}");
        assert!(count(&t, "выбор — перегон на bsc_dex") == 1, "{t:#?}");
    });
}

/// Нулевые IOC кнопки: каждый раз снова оценка, предел stuck.unsent_retries_max (2) — алерт; круг конечен.
#[test]
fn relay_button_retries_are_counted() {
    big(async {
        let s = ready("b-empty").await;
        s.replies(&[Reply::Empty; 5]);
        manual_relay::run(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders(), vec![top(); 3], "{t:#?}");
        assert_eq!(s.saved(ID).step, Step::WaitingHuman, "{t:#?}");
    });
}

/// Под пределом части новый отрез не нужен (все уровни годные), но повтор шлюза по худшему стакану ниже уровней той
/// котировки не опускается.
#[test]
fn whole_part_keeps_its_floor_on_gateway_retry() {
    big(async {
        let s = ready("b-floor").await;
        let rule = Rule {
            id: 0,
            event: ErrorCode::OrderNotFilled,
            condition: None,
            action: RuleAction::Retry { attempts: 1, pause_ms: 1 },
            scope: RuleScope::All,
            enabled: true,
        };
        let db = &s.core.inner.deps.db;
        arb::storage::rules::create(db, rule, "тест").await.unwrap();
        s.replies(&[Reply::Empty]);
        s.bingx.0.after_order.lock().unwrap().push_back(level("0.005", "200000"));
        let x = deal(ID, Q, "960");
        arb::core::relay_part::market(&s.core, x, d("82216.39"), true).await;
        assert_eq!(s.orders()[..2], [top(), top()], "{:#?}", s.lines(ID));
    });
}

/// «Продать сейчас»: всё, как раньше, и строка о хвосте до ордера; отказ по цене — рыночный на то же количество.
#[test]
fn sell_now_names_the_tail() {
    big(async {
        let s = ready("b-now").await;
        s.replies(&[Reply::Refuse("price")]);
        market(&s.core, deal(ID, Q, "960"), BUTTON).await;
        let t = s.lines(ID);
        let kinds: Vec<_> = s.orders().iter().map(|o| (o.0, o.1)).collect();
        assert_eq!(kinds, vec![(false, d(Q)), (true, d(Q))], "{t:#?}");
        let tail = "из них 31345.47 DEOD ниже цены покупки (0.008454), выручка за них 3.95 USDT";
        let at = t.iter().position(|l| l.contains(tail)).expect("строки о хвосте нет");
        assert!(at < t.iter().position(|l| l.starts_with("Котировка продажи")).unwrap(), "{t:#?}");
    });
}

/// Подтверждение кнопки до нажатия — с тем же хвостом.
#[test]
fn sell_now_preview_names_the_tail() {
    big(async {
        let s = ready("b-preview").await;
        let mut x = deal(ID, Q, "960");
        x.step = Step::Halted;
        arb::core::ledger::save(&s.core, &x).await;
        let text = s.core.manual_sale_preview(&format!("d.{ID}"), false).await.unwrap();
        assert!(text.contains("из них 31345.47 DEOD ниже цены покупки"), "{text}");
        assert!(text.contains("выручка за них 3.95 USDT"), "{text}");
    });
}
