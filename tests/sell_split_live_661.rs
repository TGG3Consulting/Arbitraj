//! Файл: tests/sell_split_live_661.rs
//! Что делает: решение 661 на живом ядре (стенд tests/deod_661_common: стаканы — запись BingX DEOD 23.12.2026, ответы на
//! ордера составлены по формату) — первая продажа с мусорным хвостом и без него, повторы, пыль, пределы, отказы.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, relay_here, ledger), tests/deod_661_common.
mod deod_661_common;

use arb::core::Core;
use arb::core::deal::Step;
use arb::core::sell::sell_or_stuck;
use arb::gateway::errors::ErrorCode;
use arb::gateway::rules::{Rule, RuleAction, RuleScope};
use deod_661_common::shop::Reply;
use deod_661_common::*;
use rust_decimal::Decimal;

const ID: &str = "661-DEOD";
const TOP: &str = "82216.39";

/// Один лимитный ордер на годный верх.
fn top() -> (bool, Decimal, Decimal) {
    (false, d(TOP), d("0.0122"))
}

/// Правило шлюза «повторить один раз» для «ордер не исполнился».
async fn retry_rule(core: &Core) {
    let rule = Rule {
        id: 0,
        event: ErrorCode::OrderNotFilled,
        condition: None,
        action: RuleAction::Retry { attempts: 1, pause_ms: 1 },
        scope: RuleScope::All,
        enabled: true,
    };
    arb::storage::rules::create(&core.inner.deps.db, rule, "тест").await.unwrap();
}

/// DEOD целиком: первый ордер — LIMIT 82 216,39 по 0,0122; хвост 31 345,47 по дну не продан — алерт со строкой остатка.
/// Подтверждённого снимка единиц у монеты нет (случай 660: снимок ждёт обновления) — отрез всё равно есть.
#[test]
fn deod_sells_the_top_and_keeps_the_tail() {
    big(async {
        let s = stand("deod", frame(N67)).await;
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders(), vec![top()], "{t:#?}");
        let x = s.saved(ID);
        assert_eq!((x.step, x.qty, x.sells.len()), (Step::WaitingHuman, d("31345.47"), 1), "{t:#?}");
        assert!(t.iter().any(|l| l.starts_with("Продажа части: 82216.39 из 113561.86")), "{t:#?}");
        assert!(
            t.iter().any(|l| l.contains("Остаток 31345.47 DEOD: здесь 3.95 USDT, цена покупки 264.98 USDT (-98.5 %)")
                && l.contains("Выручка проданной части ждёт решения")),
            "{t:#?}"
        );
    });
}

/// Обычная продажа без хвоста: одна котировка, один лимитный ордер на всё по последнему нужному уровню, граница
/// пере-замера в запросе — как раньше; строк решения 661 в хронологии нет.
#[test]
fn plain_sale_is_unchanged() {
    big(async {
        let s = stand("plain", frame(N67)).await;
        sell_or_stuck(&s.core, deal(ID, "80000", "676")).await;
        assert_eq!(s.orders(), vec![(false, d("80000"), d("0.0122"))]);
        assert_eq!(*s.bingx.0.quotes.lock().unwrap(), 1);
        assert!(s.bingx.0.orders.lock().unwrap()[0].0.remeasure.is_some());
        assert_eq!(s.saved(ID).step, Step::Closed);
        assert!(!s.lines(ID).iter().any(|l| l.contains("661")));
    });
}

/// Б1: IOC части снят без исполнения, стакан стал №75 — «здесь» в «Перегоне» считается на всё количество (628,74), и
/// алерт показывает убыток от него, а не от части с оценкой хвоста.
#[test]
fn empty_ioc_does_not_leak_the_part() {
    big(async {
        let s = stand("empty", frame(N67)).await;
        s.replies(&[Reply::Empty]);
        s.bingx.0.after_order.lock().unwrap().push_back(frame(N75));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders(), vec![top()], "{t:#?}");
        assert_eq!(s.saved(ID).step, Step::WaitingHuman);
        let a = s.core.inner.alerts.lock().unwrap();
        let loss = a.values().next().unwrap().0.loss_usdt.unwrap();
        assert_eq!((d("978") - loss).round_dp(2), d("628.74"), "{t:#?}");
    });
}

/// Б2: доля сделки по факту счёта меньше учёта — часть и хвост считаются от доли.
#[test]
fn part_follows_the_share() {
    big(async {
        let s = stand("share", frame(N67)).await;
        *s.bingx.0.coin.lock().unwrap() = d("113000");
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders(), vec![top()], "{t:#?}");
        assert_eq!(s.saved(ID).qty, d("30783.61"), "{t:#?}");
    });
}

/// Б2: «мало средств» — часть пересчитана заново и у первой продажи, и у продажи режима (итог ≥ 0, правило порога 0).
#[test]
fn short_balance_recounts_the_part() {
    big(async {
        for mode in [false, true] {
            let s = stand(&format!("short-{mode}"), frame(N67)).await;
            s.replies(&[Reply::Short]);
            s.bingx.0.coin_after.lock().unwrap().push_back(d("113000"));
            let x = deal(ID, Q, "960");
            if mode {
                arb::core::relay_here::sell_here(&s.core, x, "тест").await;
            } else {
                sell_or_stuck(&s.core, x).await;
            }
            let t = s.lines(ID);
            assert_eq!(s.orders(), vec![top(), top()], "{t:#?}");
            assert_eq!(s.saved(ID).qty, d("30783.61"), "{t:#?}");
        }
    });
}

/// Повтор по правилу шлюза берёт свежий стакан (верх ушёл, до 200 000 по 0,005), но заявка не дешевле нижней цены части.
#[test]
fn gateway_retry_never_goes_below_the_part_price() {
    big(async {
        let s = stand("retry", frame(N67)).await;
        retry_rule(&s.core).await;
        s.replies(&[Reply::Empty]);
        s.bingx.0.after_order.lock().unwrap().push_back(level("0.005", "200000"));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        assert_eq!(s.orders()[..2], [top(), top()], "{t:#?}");
        assert!(s.saved(ID).sells.is_empty(), "{t:#?}");
    });
}
