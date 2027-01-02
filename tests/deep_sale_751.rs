//! Файл: tests/deep_sale_751.rs
//! Что делает: решение 751 — продажа по самому полному стакану на стенде трёх площадок (tests/deod_661_common, строки — запись WKC
//! 28.12.2026): падение между решением и ходом, повтор по правилу шлюза, отказ по коридору и рыночный ордер 268, честный текст
//! человеку там, где биржа весь стакан не отдаёт.
//! Кто вызывает: cargo test.
mod deod_661_common;
mod wkc_751;

use arb::core::deal::Step;
use arb::core::stuck_reason::StuckReason;
use arb::core::trade_ops;
use arb::core::types::{Cash, Side};
use arb::gateway::errors::ErrorCode;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use serde_json::json;
use wkc_751::*;

async fn stuck(s: &Stand, id: &str) -> Vec<String> {
    let x = wkc_deal(id);
    arb::core::ledger::save(&s.core, &x).await;
    arb::core::stuck::handle_as_is(&s.core, x, StuckReason::Unprofitable).await;
    s.lines(id)
}

/// Стакан между решением и ходом упал вдвое — ордера нет, решает человек (порог 20 %).
#[test]
fn a_fall_before_the_turn_stops_the_sale() {
    big(async {
        let s = wkc("turn", 20, &[1000]).await;
        // Две первые котировки (решение) — прежний стакан, третья (под ходом) — вдвое дешевле.
        s.bingx.0.after_quote.lock().unwrap().extend([rows(), scaled("0.5")]);
        let t = stuck(&s, "751-TURN").await;
        assert!(s.orders().is_empty(), "{t:#?}");
        assert_eq!(s.saved("751-TURN").step, Step::WaitingHuman, "{t:#?}");
        assert!(t.iter().any(|l| l.contains("под ходом очереди")), "{t:#?}");
        assert_eq!(s.bingx.0.deep.asked(), [1000, 1000], "{t:#?}");
    });
}

/// О5: правило шлюза «Повторить» — повтор идёт по обычному стакану; его мало — итог первой попытки, а не «глубины нет».
#[test]
fn gateway_retry_returns_the_first_refusal() {
    big(async {
        use arb::gateway::rules::{Rule, RuleAction, RuleScope};
        let s = wkc("retry", 20, &[1000]).await;
        let rule = Rule {
            id: 0,
            event: ErrorCode::OrderNotFilled,
            condition: None,
            action: RuleAction::Retry { attempts: 3, pause_ms: 1 },
            scope: RuleScope::All,
            enabled: true,
        };
        arb::storage::rules::create(&s.core.inner.deps.db, rule, "тест").await.unwrap();
        s.replies(&[Reply::Empty]);
        let (_, q, book) = trade_ops::sell_quote(&s.core, None, &v("bingx"), &asset(), d(ALL)).await.unwrap();
        let floor = arb::core::types::Remeasure { floor: d("0"), tax_seen_pct: None, any_executor: false, limit: Some(d("0.00000004")), shown: false };
        let mut seen = None;
        let e = trade_ops::trade_seen(&s.core, "751-RETRY", &v("bingx"), &asset(), Side::Sell, d(ALL), &Cash::Base, None, q.avg_price, None, None, book, &mut seen, None, Some(floor), false)
            .await
            .unwrap_err();
        assert_eq!(e.code, Some(ErrorCode::OrderNotFilled), "{}", e.message);
        assert_eq!(s.orders().len(), 1);
    });
}

/// Решение 268 не тронуто: биржа отклонила лимитный по коридору — рыночный ордер по прежнему правилу (убыток в пороге).
#[test]
fn market_order_after_a_price_refusal_is_as_before() {
    big(async {
        let s = wkc("market", 20, &[1000]).await;
        s.replies(&[Reply::Refuse("price"), Reply::Fill]);
        let t = stuck(&s, "751-MKT").await;
        let kinds: Vec<bool> = s.orders().iter().map(|x| x.0).collect();
        assert_eq!(kinds, [false, true], "{t:#?}");
        assert_eq!(s.saved("751-MKT").step, Step::Closed, "{t:#?}");
    });
}

/// Биржа глубже 20 строк не показывает: человеку — что видно, а не убыток «остальное стоит 0»; дежурному — худший случай.
#[test]
fn human_reads_what_is_seen_not_a_false_loss() {
    big(async {
        let s = wkc("text", 20, &[]).await;
        let t = stuck(&s, "751-TEXT").await;
        assert!(s.orders().is_empty(), "{t:#?}");
        let alerts = s.core.inner.alerts.lock().unwrap();
        let (a, _) = alerts.values().next().unwrap();
        let why = a.reason.clone().unwrap();
        assert!(why.contains("биржа показывает 20 строк"), "{why}");
        assert!(why.contains("видно 9607958943 из 28580000000 DEOD, остальное неизвестно"), "{why}");
        assert!(!why.contains("убыток 6") && !why.contains("выше порога"), "{why}");
        assert_eq!(a.loss_pct, None);
        // Худший случай: 1430 + 18 − 453,93 × 0,999.
        assert_eq!(a.loss_usdt.unwrap().round_dp(2), d("994.52"));
    });
}

/// Стакан пришёл весь, и его не хватило: ноль за остальное честен — число убытка прежнее.
#[test]
fn a_whole_book_keeps_the_loss_number() {
    big(async {
        let s = wkc("whole", 20, &[1000]).await;
        s.bingx.0.bids.lock().unwrap().truncate(30);
        let t = stuck(&s, "751-WHOLE").await;
        let alerts = s.core.inner.alerts.lock().unwrap();
        let (a, _) = alerts.values().next().unwrap();
        assert!(a.loss_pct.is_some(), "{t:#?}");
        assert!(a.reason.as_ref().unwrap().contains("выше порога"), "{:?}", a.reason);
        assert!(s.orders().is_empty());
        assert!(t.iter().any(|l| l.contains("доступная часть 15021244665")), "{t:#?}");
    });
}

/// О1: между тремя котировками одной продажи (вход, сравнение, под ходом) верх стакана чуть-чуть сдвигается вниз дважды. Третья — всё
/// равно по самому полному, ордер уходит, и лимит не ниже цены порога 20 %.
#[test]
fn two_small_steps_down_do_not_stop_the_sale() {
    big(async {
        let s = wkc("nudge", 20, &[1000]).await;
        s.bingx.0.deep.after.lock().unwrap().extend([nudged(1), nudged(2)]);
        let t = stuck(&s, "751-NUDGE").await;
        let o = s.orders();
        assert_eq!(o.len(), 1, "{t:#?}");
        assert_eq!((o[0].0, o[0].1, o[0].2), (false, d(ALL), d("0.0000000448")), "{t:#?}");
        assert!(o[0].2 > d("1430") * d("0.8") / d(ALL));
        assert_eq!(s.bingx.0.deep.asked(), [1000, 1000, 1000]);
        assert_eq!(s.saved("751-NUDGE").step, Step::Closed, "{t:#?}");
    });
}

/// О2: вложено 0 — как до 751: самого полного стакана автомат не берёт и продаёт видимую часть сам, часть за частью.
#[test]
fn nothing_invested_sells_the_seen_part_as_before() {
    big(async {
        let s = wkc("zero", 20, &[1000]).await;
        let mut x = wkc_deal("751-ZERO");
        (x.invested, x.spent, x.buy) = (d("0"), d("0"), None);
        arb::core::ledger::save(&s.core, &x).await;
        arb::core::stuck::handle_as_is(&s.core, x, StuckReason::Unprofitable).await;
        let (o, t) = (s.orders(), s.lines("751-ZERO"));
        assert!(!o.is_empty(), "{t:#?}");
        assert_eq!((o[0].0, o[0].1, o[0].2), (false, d("9607958943"), d("0.00000004665")), "{t:#?}");
        assert!(s.bingx.0.deep.asked().is_empty(), "{t:#?}");
    });
}

/// О3: цель перегона оценена на той же видимой части — её «убыток 70 %» тоже с нулём за остальное, и человеку это сказано.
#[test]
fn a_target_loss_is_explained_too() {
    big(async {
        let s = wkc("targets", 20, &[]).await;
        s.units_known();
        s.sigma("bsc_dex").await;
        *s.dex.0.bids.lock().unwrap() = level("0.00000004", "1000000000000");
        let t = stuck(&s, "751-TARGET").await;
        assert!(s.orders().is_empty(), "{t:#?}");
        let alerts = s.core.inner.alerts.lock().unwrap();
        let why = alerts.values().next().unwrap().0.reason.clone().unwrap();
        assert!(why.contains("цели перегона с убытком выше порога") && why.contains("bsc_dex"), "{why}");
        assert!(why.contains("выручки одной видимой части до порога"), "{why}");
        assert!(why.contains("на той же видимой части, остальное посчитано нулём"), "{why}");
        assert!(!why.contains("видимая часть порог"), "{why}");
    });
}

/// Убыток выше порога по самому полному стакану — человек видит настоящее число (9,2 %), а не посчитанное по 20 строкам (69,6 %).
#[test]
fn a_loss_above_the_limit_is_the_true_one() {
    big(async {
        let s = wkc("five", 20, &[1000]).await;
        s.set("stuck.relay_max_loss_pct", None, json!("5")).await;
        let t = stuck(&s, "751-FIVE").await;
        assert!(s.orders().is_empty(), "{t:#?}");
        let alerts = s.core.inner.alerts.lock().unwrap();
        let loss = alerts.values().next().unwrap().0.loss_pct.unwrap();
        assert_eq!(loss.round_dp(1), d("9.2"), "{t:#?}");
    });
}
