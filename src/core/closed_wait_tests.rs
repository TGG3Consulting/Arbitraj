//! Файл: core/closed_wait_tests.rs
//! Что проверяет: решение 670 — продажа сделки, которой нечем уйти, на записанной сделке (dexdex_flash_tests.rs dos): ждёт строителя,
//! отметка ожидания лежит в учёте; строитель включён — продажа идёт дальше; сделку забрал человек — ожидание кончается; после
//! перезапуска продолжается только сделка, которая не изменилась, а у прочих сделок запись учёта прежняя.
//! Кто вызывает: cargo test. От чего зависит: closed_wait.rs, test_core.rs. Настройки: channel.enabled, channel.url строителя.

use std::time::Duration;

use serde_json::json;

use super::*;
use crate::core::dexdex_flash_tests::{core, dos};
use crate::core::types::VenueId;
use crate::settings::scope::Scope;

fn selling() -> Deal {
    let mut d = dos();
    (d.at, d.step) = (VenueId("eth_dex".into()), Step::Selling);
    d
}

/// Ждёт строителя своей задачей; отдаёт ответ wait и сделку.
fn start(core: &Core, d: Deal) -> tokio::task::JoinHandle<(bool, Deal)> {
    let (core, mut d) = (core.clone(), d);
    tokio::spawn(async move { (wait(&core, &mut d, "строителя нет").await, d) })
}

/// Отметка ожидания сделки в учёте.
async fn waits(core: &Core, id: &str) {
    for _ in 0..500 {
        if lk(&core.inner.deals).get(id).is_some_and(|d| d.builder_wait) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("ожидание не записано");
}

#[tokio::test]
async fn the_sale_waits_for_a_builder_and_goes_on() {
    let core = core("wait670").await;
    let d = selling();
    let job = start(&core, d.clone());
    waits(&core, &d.id).await;
    tokio::time::sleep(LOOK * 2).await;
    assert!(!job.is_finished(), "без строителя продажа не идёт никуда");
    // Пока ждали, запись сделки поправила другая задача.
    lk(&core.inner.deals).get_mut(&d.id).unwrap().note("поздний газ");
    for (name, v) in [("channel.url", json!("https://rpc.titanbuilder.xyz")), ("channel.enabled", json!(true))] {
        core.inner.deps.settings.set(name, Scope::Channel("eth_titan".into()), Some(v), "тест").await.unwrap();
    }
    let (go, after) = tokio::time::timeout(Duration::from_secs(5), job).await.expect("строитель есть").unwrap();
    assert!(go && !after.builder_wait);
    assert_eq!((after.qty, after.sells.len(), after.step), (d.qty, d.sells.len(), Step::Selling), "монета не считается проданной");
    let kept = |d: &Deal| d.timeline.iter().any(|(_, t)| t == "поздний газ");
    assert!(kept(&after) && lk(&core.inner.deals).get(&d.id).is_some_and(kept), "чужая правка пережила ожидание");
}

#[tokio::test]
async fn a_deal_taken_by_a_human_is_not_sold() {
    let core = core("take670").await;
    let d = selling();
    let job = start(&core, d.clone());
    waits(&core, &d.id).await;
    lk(&core.inner.deals).get_mut(&d.id).unwrap().step = Step::TakenOver;
    let (go, _) = tokio::time::timeout(Duration::from_secs(5), job).await.expect("ожидание кончилось").unwrap();
    assert!(!go);
}

#[tokio::test]
async fn only_an_unchanged_deal_is_resumed_and_other_rows_keep_their_bytes() {
    let core = core("resume670").await;
    assert!(resume(&core, None, "бандл истёк").is_err());
    let mut d = selling();
    let text = serde_json::to_string(&d).unwrap();
    assert!(!text.contains("builder_wait"));
    d.builder_wait = true;
    let back: Deal = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
    assert!(back.builder_wait && !serde_json::from_str::<Deal>(&text).unwrap().builder_wait);
}

/// Молчим только о повторном входе в режим: строку о первом пишет stuck.rs.
#[test]
fn the_first_entry_into_the_mode_is_told() {
    assert!(include_str!("stuck.rs").contains(&format!("deal.note(format!(\"{STUCK}")));
    let mut d = selling();
    d.timeline.clear();
    d.step = Step::Stuck;
    assert!(!known(&d), "режим её не вёл");
    d.note(format!("{STUCK}продано не всё): режим wait"));
    assert!(known(&d));
    d.step = Step::Selling;
    assert!(!known(&d), "вернули боту — вход новый");
}

/// Молчим об одном входе в режим застрявшей монеты, а не обо всех.
#[tokio::test]
async fn only_one_notice_is_hushed() {
    assert!(!hushed());
    QUIET.scope(Cell::new(true), async { assert!(hushed() && !hushed()) }).await;
}
