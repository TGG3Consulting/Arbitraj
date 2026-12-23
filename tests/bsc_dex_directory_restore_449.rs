//! Решение 449 (TASKS, вопрос «restore справочника стирает срок/ошибку при пересборке подписки»): запись SQLite при
//! пересборке подписки не стирает tried_at и ошибку монеты в памяти; память свежее записи — запись не берётся.
//! Данные — запись индексатора tests/data/indexers_2026-10-24 (пулы CAKE стр. 1 и отказ HTTP 400 стр. 3 списка DEX
//! как ошибка запроса на странице 1), время — метки «at» этих ответов.
use arb::venues::bsc_dex::directory::gt_http::answer;
use arb::venues::bsc_dex::directory::restore::merge;
use arb::venues::bsc_dex::directory::{TokenEntry, gt_parse};
use chrono::{DateTime, Utc};
use serde_json::Value;

fn rec() -> Value {
    let text = std::fs::read_to_string("tests/data/indexers_2026-10-24/arb_indexers_2026-10-24.json").unwrap();
    serde_json::from_str(&text).unwrap()
}

fn at(all: &Value, name: &str) -> DateTime<Utc> {
    all[name]["at"].as_str().unwrap().parse().unwrap()
}

/// Запись SQLite монеты CAKE: пулы из ответа, fetched_at — время ответа; tried_at и ошибки в SQLite нет (store.rs).
fn stored(all: &Value) -> TokenEntry {
    TokenEntry {
        ticker: "CAKE".into(),
        fetched_at: Some(at(all, "gt_pools_CAKE_p1")),
        pools: gt_parse::pools(all["gt_pools_CAKE_p1"]["body"].as_str().unwrap()).unwrap(),
        pages: 1,
        ..TokenEntry::default()
    }
}

#[test]
fn resubscribe_keeps_try_time_and_error() {
    let all = rec();
    let page3 = &all["gt_dexes_bsc_p3"];
    let error = answer(400, 1, page3["body"].as_str().unwrap(), "/x").unwrap_err().message;
    let mem = TokenEntry {
        tried_at: Some(at(&all, "gt_dexes_bsc_p3")),
        error: Some(error.clone()),
        ..stored(&all)
    };
    let got = merge(Some(&mem), stored(&all)).expect("запись не свежее памяти — берётся");
    assert_eq!(got.tried_at, mem.tried_at, "срок последнего запроса не стёрт");
    assert_eq!(got.error.as_deref(), Some(error.as_str()), "ошибка не стёрта");
    assert_eq!(got.pools.len(), 20);
}

#[test]
fn restart_takes_record_and_fresher_memory_wins() {
    let all = rec();
    let first = merge(None, stored(&all)).expect("после перезапуска памяти нет — запись");
    assert_eq!((first.tried_at, first.error), (None, None));
    // Память свежее: монета перечитана после записи (время ответа DOGE позже CAKE).
    let fresher = TokenEntry { fetched_at: Some(at(&all, "gt_pools_DOGE_p1")), ..stored(&all) };
    assert!(merge(Some(&fresher), stored(&all)).is_none());
    // Новая монета подписки (prepare: пустая запись в памяти) — запись SQLite целиком.
    let fresh = merge(Some(&TokenEntry::default()), stored(&all)).unwrap();
    assert_eq!(fresh.fetched_at, Some(at(&all, "gt_pools_CAKE_p1")));
}
