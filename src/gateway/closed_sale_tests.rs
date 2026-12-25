//! Файл: gateway/closed_sale_tests.rs
//! Что проверяет: решение 670 — запись закрытой продажи: счёт переживает возврат в ядро, причина берётся один раз; человеку говорят раз в
//! `every` блоков; просьбу забрать принимают, только пока продажа идёт, и она не переживает конец продажи.
//! Кто вызывает: cargo test. От чего зависит: closed_sale.rs. Настроек нет.

use super::*;

#[test]
fn count_survives_the_core_and_reason_is_taken_once() {
    assert_eq!(take("д670"), None);
    assert_eq!((missed("д670", 10, 11).tries, missed("д670", 11, 13).blocks), (1, 3));
    hand("д670", Why::NoBuilder);
    assert_eq!((take("д670"), take("д670")), (Some(Why::NoBuilder), None));
    assert_eq!(missed("д670", 20, 20).tries, 3);
    done("д670");
    assert_eq!(missed("д670", 20, 21), Count { tries: 1, secs: 0, blocks: 1 });
    done("д670");
}

#[test]
fn the_owner_is_told_once_per_step() {
    let d = "д670-шаг";
    assert_eq!(due(d, 5), None);
    let told: Vec<bool> = (11..=22).map(|head| (missed(d, 10, head), due(d, 5).is_some()).1).collect();
    assert_eq!(told.iter().filter(|t| **t).count(), 2, "5 и 10 блоков: {told:?}");
    assert!(told[4] && told[9]);
    done(d);
}

#[test]
fn a_sale_can_be_asked_for_only_while_it_goes() {
    let d = "д670-забрать";
    assert!(!ask(d, "Т"), "продажи нет");
    let busy = start(d);
    assert!(ask(d, "Т") && asked(d));
    drop(busy);
    assert!(!asked(d) && !ask(d, "Т"), "кончилась — просить нечего");
    // Возвращена ядру: просьба дождётся его, даже если пришла между адаптером и ядром.
    let busy = start(d);
    hand(d, Why::Missed);
    drop(busy);
    assert!(ask(d, "Т"));
    assert_eq!((take(d), idle(d), idle(d)), (Some(Why::Missed), Some("Т".into()), None));
    assert!(!ask(d, "Т"));
    done(d);
}
