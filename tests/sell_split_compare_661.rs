//! Файл: tests/sell_split_compare_661.rs
//! Что делает: решение 661 — остаток против других площадок на живом ядре (стенд tests/deod_661_common, ПРОВЕРКА
//! МЕХАНИЗМА: цены площадок заданы тестом): «здесь не хуже» — только при полном сравнении; цель с убытком остатка выше
//! порога не годится; лучше там — едет. Убыточная сделка без прежних продаж — по порогу сделки, как раньше. Ф5.
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, relay_here, relay_part_target), tests/deod_661_common.
mod deod_661_common;

use deod_661_common::*;

/// НБ1, без прежних продаж: здесь убыток выше порога, цель хуже или целей нет — алерт, ордеров нет, как раньше.
#[test]
fn losing_deal_without_sales_keeps_the_threshold() {
    big(async {
        for open in [true, false] {
            let s = both(&format!("nosales-{open}"), "0.004", "0.003").await;
            s.coins(open, &["bingx", "bsc_dex"]);
            let t = run(&s, deal(REST, LEFT, "265")).await;
            waits(&s, &t);
            assert!(!t.iter().any(|l| l.contains("Остаток")), "{t:#?}");
        }
    });
}

/// НБ2: одна цель оценена и хуже, лучшая — без σ: это не сравнение, действует порог на остатке.
#[test]
fn partial_comparison_is_not_a_comparison() {
    big(async {
        let s = stand("partial", level("0.000126", "500000")).await;
        s.units_known();
        s.sigma("poloniex").await;
        s.coins(true, &["bingx", "bsc_dex", "poloniex"]);
        *s.polo.0.bids.lock().unwrap() = level("0.0001", "1000000");
        *s.bingx.0.coin.lock().unwrap() = d(LEFT);
        let t = run(&s, tail()).await;
        waits(&s, &t);
    });
}

/// Сравнение полное, здесь не хуже: продажа здесь. Та же пара, но оценка лучшей цели выше выручки под ходом — ордера по
/// этому сравнению нет, дальше порог остатка.
#[test]
fn compared_rest_sells_only_not_below_the_best_target() {
    big(async {
        let s = both("compared", "0.0080", "0.0077").await;
        let t = run(&s, tail()).await;
        assert_eq!(s.orders(), vec![(false, d(LEFT), d("0.0080"))], "{t:#?}");
        assert!(t.iter().any(|l| l.contains("перегон не выгоднее")), "{t:#?}");
        for (price, than) in [("0.00128", "280"), ("0.0080", "280")] {
            let s = both(&format!("than-{price}"), price, "0.0077").await;
            let x = tail();
            arb::core::ledger::save(&s.core, &x).await;
            arb::core::relay_here::sell_compared(&s.core, x, "тест", d(than)).await;
            let t = s.lines(REST);
            assert!(t.iter().any(|l| l.contains("условие не подтвердилось")), "{t:#?}");
            // 0,0080 — 5,5 % ниже себестоимости: в пороге, продан по порогу; 0,00128 — человеку.
            if price == "0.0080" {
                assert_eq!(s.orders().len(), 1, "{t:#?}");
            } else {
                waits(&s, &t);
            }
        }
    });
}

/// СД2: убыток остатка на цели выше порога (сделка при этом в плюсе) — туда не везём; здесь тоже выше — человеку.
#[test]
fn rest_is_not_relayed_into_its_own_loss() {
    big(async {
        let s = both("overloss", "0.000126", "0.005").await;
        let t = run(&s, tail()).await;
        waits(&s, &t);
        assert!(t.iter().any(|l| l.contains("с убытком выше порога")), "{t:#?}");
        assert!(!t.iter().any(|l| l.starts_with("Перегон на")), "{t:#?}");
    });
}

/// Там лучше — остаток едет: «Перегон на bsc_dex», здесь по дну не продан (вывод стенд отклоняет — дальше человек).
#[test]
fn tail_goes_to_the_better_venue() {
    big(async {
        let s = both("go", "0.000126", "0.0084").await;
        let t = run(&s, tail()).await;
        waits(&s, &t);
        assert!(t.iter().any(|l| l.starts_with("Перегон на")), "{t:#?}");
    });
}

/// Ф5: на Poloniex глубина 36 352,592 монеты — столько там и продаётся: комиссия вывода 33 уже вычтена из прихода.
#[test]
fn target_depth_is_not_inflated_by_the_fee() {
    big(async {
        let s = stand("depth", frame(N67)).await;
        s.units_known();
        *s.polo.0.bids.lock().unwrap() = level("0.005943", "36352.592");
        let x = deal(REST, Q, "960");
        let r = arb::core::relay_part_target::eval(&s.core, &x, &v("poloniex"), &asset(), None, None, &arb::core::relay_target::Leg::default()).await;
        assert_eq!(r.unwrap().s, d("36352.592"));
    });
}
