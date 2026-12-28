//! Файл: tests/deep_book_751.rs
//! Что делает: решение 751 — стакана не хватило на всё количество → бот один раз берёт самый полный стакан биржи и решает
//! по нему. Живое ядро и настоящий адаптер XT (стенд tests/deep_751_common), стакан — запись WKC на MEXC 28.12.2026.
//! Сервер считает запросы по каждому limit: 20 — обычный снимок, 500 — самый полный у XT.
//! До решения 751: ни одного запроса с limit = 500, убыток посчитан по 20 строкам, сделка ждёт человека.
//! Кто вызывает: cargo test. Моков решений бота нет.
mod deep_751_common;

use arb::core::deal::Step;
use deep_751_common::*;
use rust_decimal::Decimal;
use serde_json::json;

/// Живой случай: «Перегон», порог 20 %. Все монеты берут 47 строк — продажа здесь, убыток около 7,9 %.
#[test]
fn wkc_sells_by_the_full_book() {
    big(async {
        let s = stand("wkc", bids()).await;
        s.stuck(deal("751-WKC", Q, INVESTED)).await;
        let (x, t) = (s.saved("751-WKC"), s.lines("751-WKC"));
        assert_eq!(s.srv.asked(20), 1, "обычный снимок — один");
        assert_eq!(s.srv.asked(500), 1, "самый полный — один: {t:#?}");
        let o = s.srv.orders();
        assert_eq!(o.len(), 1, "{t:#?}");
        assert_eq!((o[0].0, o[0].1, o[0].2), (d("0.0000000448"), d(Q), d(Q)), "{t:#?}");
        assert_eq!(x.step, Step::Closed, "{t:#?}");
        // Хронология не говорит «стакан потока устарел» о самом полном стакане.
        let line = t.iter().find(|l| l.starts_with("Котировка продажи на xt")).unwrap();
        assert!(line.contains("полному стакану") && line.contains("284 строк"), "{line}");
        assert!(!line.contains("устарел"), "{line}");
    });
}

/// Хватило обычного стакана — глубокого запроса нет, цена та же.
#[test]
fn enough_rows_ask_nothing_more() {
    big(async {
        let s = stand("enough", bids()).await;
        let (_, q) = s.value("9000000000").await.unwrap();
        assert_eq!(q.fillable_qty, d("9000000000"));
        s.stuck(deal("751-FIT", "9000000000", "400")).await;
        assert_eq!((s.srv.asked(20), s.srv.asked(500)), (1, 0));
        assert_eq!(s.srv.orders()[0].0, d("0.00000004676"));
    });
}

/// Не хватило и в полном (30 строк): доступное — по полному, а не по 20 строкам. Часть и её убыток — tests/deep_sale_751.rs (у
/// этого стенда потока нет, а доступная часть решения 528 считается только при живом потоке — как и раньше).
#[test]
fn part_is_counted_by_the_full_book() {
    big(async {
        let rows: Vec<_> = bids().into_iter().take(30).collect();
        let all: Decimal = rows.iter().map(|x| d(&x.1)).sum();
        let top: Decimal = rows.iter().take(20).map(|x| d(&x.1)).sum();
        let s = stand("part", rows).await;
        s.stuck(deal("751-PART", Q, INVESTED)).await;
        let t = s.lines("751-PART");
        assert_eq!(s.srv.asked(500), 1, "{t:#?}");
        assert!(s.srv.orders().is_empty(), "{t:#?}");
        assert_eq!(s.saved("751-PART").step, Step::WaitingHuman);
        let why = s.value(Q).await.unwrap_err();
        assert!(why.contains(&format!("хватает на {all}")) && !why.contains(&top.to_string()), "{why}");
        assert!(why.contains("30 строк") && why.contains("просили 500"), "{why}");
    });
}

/// 100 котировок подряд (застрявшая монета котируется на каждый тик) — один глубокий запрос за окно.
#[test]
fn a_hundred_ticks_ask_once() {
    big(async {
        let rows: Vec<_> = bids().into_iter().take(30).collect();
        let s = stand("ticks", rows).await;
        for _ in 0..100 {
            s.value(Q).await.unwrap_err();
        }
        assert_eq!((s.srv.asked(20), s.srv.asked(500)), (1, 1));
        // Десять одновременных котировок другого стенда ждут один запрос.
        let s = stand("flight", bids()).await;
        s.srv.slow_ms.store(200, std::sync::atomic::Ordering::SeqCst);
        let all = futures_util::future::join_all((0..10).map(|_| s.value(Q))).await;
        assert!(all.iter().all(|x| x.as_ref().is_ok_and(|(_, q)| q.fillable_qty == d(Q))));
        assert_eq!(s.srv.asked(500), 1);
    });
}

/// Отказ и 429 на глубокий запрос: нынешнее поведение по обычному стакану, повтора в окне нет.
#[test]
fn refusal_keeps_the_ordinary_book() {
    big(async {
        for code in [500u16, 429] {
            let s = stand(&format!("deny{code}"), bids()).await;
            *s.srv.deny.lock().unwrap() = code;
            for _ in 0..100 {
                let e = s.value(Q).await.unwrap_err();
                assert!(e.contains("глубины хватает на 9607958943"), "{e}");
            }
            assert_eq!(s.srv.asked(500), 1, "HTTP {code}");
            assert!(s.srv.orders().is_empty());
        }
    });
}

/// Прошло venue.book_stale_ms — снимок не берётся, запрос новый (и при окне отказов 60 с).
#[test]
fn old_full_book_is_asked_again() {
    big(async {
        let rows: Vec<_> = bids().into_iter().take(30).collect();
        let s = stand("old", rows).await;
        s.set_xt("venue.book_stale_ms", json!(300)).await;
        s.value(Q).await.unwrap_err();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let e = s.value(Q).await.unwrap_err();
        assert!(e.contains("30 строк"), "часть после окна — снова по полному: {e}");
        assert_eq!(s.srv.asked(500), 2);
    });
}
