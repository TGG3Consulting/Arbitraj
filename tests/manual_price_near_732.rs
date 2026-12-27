//! Файл: tests/manual_price_near_732.rs
//! Что делает: решение 732 — «Запрос цены» считает цель после наших же сделок, которые продадут там раньше (решение 682), и называет их.
//! Биржа — записанные покупатели ATS 25.12.2026 (tests/data/return_depth_2026-12-25), числа те же, что у оценки «Перегона»
//! (tests/return_depth_682.rs); DEX — проверка механизма на синтетической площадке (pool.rs). Соседа нет — цена прежняя.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sale_price_query), tests/{deod_661_common, return_depth_682_common}.
mod deod_661_common;
mod return_depth_682_common;

use arb::core::deal::{Deal, Step};
use deod_661_common::*;
use return_depth_682_common::pool::install;
use return_depth_682_common::*;
use rust_decimal::Decimal;

const A: &str = "8360.84";
const B: &str = "3939.28";

/// Остановленная сделка: монеты на bingx, куплена на `home` — туда же и везём, поэтому возврата выручки нет.
fn halted(home: &str, n: &str) -> Deal {
    let mut x = ours(n);
    x.direction.buy_on = v(home);
    x.step = Step::Halted;
    x
}

/// Ответ «Запроса цены» по сделке.
async fn ask(s: &Stand, x: &Deal) -> String {
    put(&s.core, x.clone());
    *s.bingx.0.coin.lock().unwrap() = x.qty;
    let r = s.core.sale_price_query(&format!("d.{}", x.id)).await;
    r.map(|r| r.text).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn an_exchange_is_priced_after_our_other_deal() {
    big(async {
        let s = stand("732-cex", level("0.004", "1000000")).await;
        s.settled().await;
        s.coins(true, &["bingx", "poloniex"]);
        *s.polo.0.bids.lock().unwrap() = recorded("11:35:15.699");
        let x = halted("poloniex", A);
        // 368,8333217 и 361,9714877 минус 0,1 % комиссии.
        let t = ask(&s, &x).await;
        assert!(t.contains("368.46 USDT") && !t.contains("Раньше там продадут"), "{t}");

        put(&s.core, rider("682-N", "bsc_dex", "poloniex", B));
        let t = ask(&s, &x).await;
        assert!(t.contains("361.61 USDT") && !t.contains("368.46"), "{t}");
        assert!(t.contains(&format!("Раньше там продадут наши сделки 682-N — {B} {COIN}")), "{t}");

        // Глубины на обоих нет — причина названа вместе с соседом.
        put(&s.core, rider("682-N", "bsc_dex", "poloniex", "10000000"));
        let t = ask(&s, &x).await;
        assert!(t.contains("глубины хватает на 0") && t.contains("682-N"), "{t}");
    });
}

#[test]
fn a_pool_is_priced_after_our_other_deal() {
    big(async {
        let s = stand("732-dex", level("0.004", "1000000")).await;
        s.settled().await;
        *s.dex.0.bids.lock().unwrap() = [level("0.0100", "10000"), level("0.0080", "100000")].concat();
        let p = install(&s, d("0.05"), Decimal::ZERO, true).await;
        let x = halted("bsc_dex", "5000");
        let t = ask(&s, &x).await;
        assert!(t.contains("49.95 USDT") && !t.contains("Раньше там продадут"), "{t}");

        // Все 13 000 монет — 124, соседу 80, нам 44 без газа одного обмена.
        put(&s.core, rider("682-N", "poloniex", "bsc_dex", "8000"));
        let t = ask(&s, &x).await;
        assert!(t.contains("43.95 USDT") && t.contains("682-N — 8000"), "{t}");

        // Пара котировок не посчиталась — прежняя цена, и о соседе не говорим.
        *p.refuse.lock().unwrap() = Some(d("8000"));
        let t = ask(&s, &x).await;
        assert!(t.contains("49.95 USDT") && !t.contains("682-N"), "{t}");
    });
}
