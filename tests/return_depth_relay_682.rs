//! Файл: tests/return_depth_relay_682.rs
//! Что делает: проверка механизма, не запись — решение 682 на живом ядре: занятая соседями цель не превращает остаток в пыль
//! и не мешает полному сравнению; сосед, появившийся после оценки, даёт ровно один пересчёт — и вместе с повтором 681;
//! кнопка выбирает по новой оценке, но не пересчитывает.
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, relay, return_depth, manual_relay), tests/deod_661_common.
mod deod_661_common;
mod return_depth_682_common;

use arb::core::deal::Step;
use arb::core::manual_relay;
use deod_661_common::*;
use return_depth_682_common::pool::install;
use return_depth_682_common::*;
use rust_decimal::Decimal;

fn count(t: &[String], what: &str) -> usize {
    t.iter().filter(|l| l.contains(what)).count()
}

/// Здесь выручка ноль. Цель пуста сама по себе — пыль, как раньше (и при соседе). Цель заняли соседи — монеты живые.
#[test]
fn a_crowded_target_is_not_dust() {
    big(async {
        for (name, there, ahead, dust) in [
            ("empty", level("0", "1000000"), None, true),
            ("empty-n", level("0", "1000000"), Some("5000"), true),
            ("crowded", level("0.0085", "4000"), Some("5000"), false),
        ] {
            let s = both(&format!("682-dust-{name}"), "0", "0.0085").await;
            *s.dex.0.bids.lock().unwrap() = there;
            if let Some(q) = ahead {
                put(&s.core, rider("682-N", "poloniex", "bsc_dex", q));
            }
            let t = run(&s, deal(REST, LEFT, "265")).await;
            let x = s.saved(REST);
            assert_eq!((x.step == Step::Closed, x.dust > Decimal::ZERO), (dust, dust), "{name}: {t:#?}");
            if !dust {
                assert_eq!((x.qty, x.step), (d(LEFT), Step::WaitingHuman), "{t:#?}");
            }
        }
    });
}

/// Остаток 661: лучшая цель занята соседом, вторая хуже, чем здесь, — сравнение полное, остаток продаётся сам.
#[test]
fn a_crowded_target_keeps_the_comparison_complete() {
    big(async {
        let s = both("682-rest", "0.0080", "0.0077").await;
        s.sigma("poloniex").await;
        s.coins(true, &["bingx", "bsc_dex", "poloniex"]);
        *s.polo.0.bids.lock().unwrap() = level("0.0084", "40000");
        put(&s.core, rider("682-N", "bsc_dex", "poloniex", "50000"));
        let t = run(&s, tail()).await;
        assert_eq!(s.orders(), vec![(false, d(LEFT), d("0.0080"))], "{t:#?}");
        assert!(count(&t, "лучшая цель bsc_dex") > 0, "{t:#?}");
        assert_eq!(journal(&s.core, "перегон на poloniex не оценён").await, Vec::<String>::new());
        assert_eq!(journal(&s.core, "нам там ничего не осталось").await.len(), 1);
    });
}

/// Сосед появился, пока считали, — один пересчёт; второй новый сосед уже не держит: перегон идёт. Дальше адреса нет —
/// повтор 681 проходит своим правом, пересчёта в нём нет.
#[test]
fn a_new_neighbour_causes_exactly_one_recount() {
    big(async {
        for news in [0, 1, 2] {
            let s = both(&format!("682-new-{news}"), "0.000126", "0.0084").await;
            let p = install(&s, Decimal::ZERO, Decimal::ZERO, true).await;
            for id in ["682-N", "682-M"].into_iter().take(news) {
                let core = s.core.clone();
                p.hooks.lock().unwrap().push_back(Box::new(move || put(&core, rider(id, "poloniex", "bsc_dex", "100"))));
            }
            let t = run(&s, tail()).await;
            assert_eq!(count(&t, "считаем ещё раз"), news.min(1), "{t:#?}");
            assert_eq!(count(&t, "Один раз выбираем выход заново"), 1, "{t:#?}");
            assert_eq!(t.iter().filter(|l| l.starts_with("Перегон на") && l.contains("доля закрытия")).count(), 2, "{t:#?}");
            assert!(!s.saved(REST).recounted);
            waits(&s, &t);
        }
    });
}

/// Кнопка: без соседа едет на bsc_dex, при занятой соседом цели продаёт здесь; пересчётов нет.
#[test]
fn the_button_uses_the_new_estimate_without_a_recount() {
    big(async {
        for (name, ahead, want) in [("free", None, "выбор — перегон на bsc_dex"), ("busy", Some("40000"), "выбор — продать здесь")] {
            let s = both(&format!("682-button-{name}"), "0.0078", "0.0085").await;
            *s.dex.0.bids.lock().unwrap() = level("0.0085", "40000");
            if let Some(q) = ahead {
                put(&s.core, rider("682-N", "poloniex", "bsc_dex", q));
            }
            manual_relay::run(&s.core, deal(REST, LEFT, "265")).await;
            let t = s.lines(REST);
            assert_eq!((count(&t, want), count(&t, "считаем ещё раз")), (1, 0), "{t:#?}");
        }
    });
}
