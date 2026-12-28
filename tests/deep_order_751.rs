//! Файл: tests/deep_order_751.rs
//! Что делает: решение 751 — ордер по самому полному стакану: цена не ниже порога убытка, снимок забыт после ордера, без
//! порога решает человек, кнопка продаёт. Стенд — tests/deep_751_common (живое ядро, адаптер XT, запись WKC 28.12.2026).
//! Кто вызывает: cargo test.
mod deep_751_common;

use arb::core::deal::Step;
use arb::core::sell::BUTTON;
use deep_751_common::*;
use serde_json::json;
use std::sync::atomic::Ordering;

/// Порог 8 %: средняя проходит (7,9 %), а последняя нужная строка 0,0000000448 дешевле цены порога — лимит ордера не
/// ниже цены, при которой убыток равен порогу: (1430 × 0,92 + комиссия 0,2 %) / количество.
#[test]
fn order_price_is_not_below_the_threshold() {
    big(async {
        let s = stand("floor", bids()).await;
        s.set("stuck.relay_max_loss_pct", json!("8.1")).await;
        s.stuck(bought(deal("751-FLOOR", Q, INVESTED))).await;
        let t = s.lines("751-FLOOR");
        let o = s.srv.orders();
        assert!(!o.is_empty(), "{t:#?}");
        let (price, _, got, sum) = o[0];
        assert!(price > d("0.0000000448"), "цена заявки {price}: {t:#?}");
        let gross = d("1317.73734830888");
        let need = (d(INVESTED) * d("0.919") + gross * d("0.002")) / d(Q);
        assert!(price >= need && price < need + d("0.00000000002"), "{price} против {need}");
        // Исполнено не всё, и ни одна монета не ушла дешевле порога; остаток дешевле своего порога — ордера нет, человек.
        assert!(got > d("0") && got < d(Q) && sum >= price * got);
        assert_eq!(o.len(), 1, "{o:?} {t:#?}");
        assert_eq!(s.saved("751-FLOOR").step, Step::WaitingHuman, "{t:#?}");
    });
}

/// Ордер ушёл и снят без исполнения — снимок забыт: следующая котировка берёт стакан заново.
#[test]
fn full_book_is_forgotten_after_our_order() {
    big(async {
        let s = stand("forget", bids()).await;
        s.srv.empty.store(true, Ordering::SeqCst);
        // С нашим ордером верхние пять строк ушли: новый расчёт обязан видеть новый стакан.
        s.srv.put_after(&bids()[5..]);
        s.set("stuck.unsent_retries_max", json!(0)).await;
        s.stuck(deal("751-FORGET", Q, INVESTED)).await;
        assert_eq!(s.srv.orders().len(), 1);
        let (_, q) = s.value(Q).await.unwrap();
        assert!(s.srv.asked(500) > 1);
        assert_eq!(q.avg_price.round_dp(15), d("0.000000046044334").round_dp(15));
    });
}

/// Без порога автомат по полному стакану не продаёт: «Ожидание» по сроку и вложенное 0 — человек.
#[test]
fn no_threshold_means_a_human() {
    big(async {
        let s = stand("wait", bids()).await;
        s.set("stuck.mode", json!("wait")).await;
        s.set("stuck.wait_ms", json!(50)).await;
        s.stuck(deal("751-WAIT", Q, INVESTED)).await;
        let t = s.lines("751-WAIT");
        assert!(s.srv.orders().is_empty(), "{t:#?}");
        assert!(matches!(s.saved("751-WAIT").step, Step::WaitingHuman | Step::Halted), "{t:#?}");
        assert!(t.iter().any(|l| l.contains("порога убытка нет")), "{t:#?}");

        let s = stand("zero", bids()).await;
        let x = deal("751-ZERO", Q, "0");
        arb::core::ledger::save(&s.core, &x).await;
        arb::core::sell::sell_or_stuck(&s.core, x).await;
        let t = s.lines("751-ZERO");
        assert!(s.srv.orders().is_empty(), "{t:#?}");
        assert!(t.iter().any(|l| l.contains("порога убытка нет")), "{t:#?}");
    });
}

/// Кнопка человека продаёт по полному стакану; подтверждение показывает цену последней строки.
#[test]
fn button_sells_by_the_full_book() {
    big(async {
        let s = stand("button", bids()).await;
        let mut x = deal("751-BTN", Q, INVESTED);
        // Возврат выручки на бирже покупки не считается: площадка покупки — та же.
        x.direction.buy_on = xt();
        x.step = Step::Halted;
        arb::core::ledger::save(&s.core, &x).await;
        let text = s.core.manual_sale_preview("d.751-BTN", false).await.unwrap();
        assert!(text.contains("0.0000000448"), "{text}");
        assert!(text.contains("284 строк"), "{text}");
        assert!(s.srv.orders().is_empty());
        x.step = Step::Selling;
        arb::core::risk_count::manual(arb::core::sell::market(&s.core, x, BUTTON)).await;
        let o = s.srv.orders();
        assert_eq!(o.len(), 1, "{:#?}", s.lines("751-BTN"));
        assert_eq!((o[0].0, o[0].2), (d("0.0000000448"), d(Q)));
    });
}
