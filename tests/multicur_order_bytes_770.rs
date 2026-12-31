//! Файл: tests/multicur_order_bytes_770.rs
//! Что проверяет: решение 770, П2.4 — обычный ордер сделки уходит на биржу байт в байт прежним: строка запроса, заголовки, тело, вид и длина своего ID; до
//! ордера — те же запросы. Покупка, лимитная и рыночная продажа, 13 бирж. Снимки tests/data/multicur_770/single/order_<биржа>.txt сняты этим же тестом на
//! сборке до пакета (44a33ee12): MULTICUR_770_WRITE=1 печатает их; на новой сборке не переснимать.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::Side;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, coin, pair, shop, wire};

/// Ордер на сервере без ответа (404): важно, что ушло.
async fn sent(v: &'static str) -> String {
    let s = shop("bytes", v).await;
    let place = bench::case(v).place;
    let on = pair(coin(v), BASE);
    let mut out = vec![];
    for what in ["покупка", "продажа", "продажа рыночным", "покупка ещё раз"] {
        let from = s.e.srv.frames().len();
        let side = if what.starts_with("покупка") { Side::Buy } else { Side::Sell };
        let req = s.ask(&on, side);
        let _ = if what == "продажа рыночным" { s.x.trade_market_sell(req).await } else { s.x.trade(req).await };
        out.push(format!("== {what}"));
        let mut done = false;
        for (head, body) in s.e.srv.frames().into_iter().skip(from) {
            let first = head.lines().next().unwrap_or_default().to_string();
            done = format!("{first} {body}").starts_with(place);
            if done {
                out.push(wire::frame(&head, &body));
                break;
            }
            out.push(format!("до ордера: {}", first.split(['?', ' ']).take(2).collect::<Vec<_>>().join(" ")));
        }
        assert!(done, "{v}, {what}: ордер не ушёл");
    }
    out.join("\n") + "\n"
}

#[tokio::test]
async fn ordinary_order_body_unchanged() {
    for v in MULTI {
        let got = sent(v).await;
        if std::env::var("MULTICUR_770_WRITE").is_ok() {
            println!("@@order_{v}\n{got}@@");
            assert_eq!(got, sent(v).await, "{v}: снимок меняется от запуска к запуску");
            continue;
        }
        let path = format!("{}/tests/data/multicur_770/single/order_{v}.txt", env!("CARGO_MANIFEST_DIR"));
        let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(got, was, "{v}: обычный ордер не тот, что у прежней сборки");
    }
}
