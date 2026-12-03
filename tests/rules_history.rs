//! Файл: tests/rules_history.rs
//! Что делает: этап 4 полного цикла (решение владельца 03.12.2026) — история изменений правил шлюза: создание пишет
//! строку «старого нет, новое правило», изменение — «старое, новое», кто и когда; изменение несуществующего правила
//! строку не пишет; фильтр по id правила. Настоящая SQLite во временной папке, без моков; правило — структура
//! (никаких рыночных данных).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::storage (db, rules, rules_history), arb::gateway::rules.

use arb::gateway::errors::ErrorCode;
use arb::gateway::rules::{Rule, RuleAction, RuleScope};
use arb::storage::db::Db;

/// Правило «отменить и не пробовать» на код (структура, без значений площадок).
fn cancel(code: ErrorCode) -> Rule {
    Rule {
        id: 0,
        event: code,
        condition: None,
        action: RuleAction::CancelNoRetry,
        scope: RuleScope::All,
        enabled: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn create_and_update_are_in_history() {
    let d = std::env::temp_dir().join(format!("arb-rules-hist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();

    let r = arb::storage::rules::create(&db, cancel(ErrorCode::RateLimited), "интерфейс")
        .await
        .unwrap();
    let mut off = r.clone();
    off.enabled = false;
    assert!(arb::storage::rules::update(&db, off, "тест").await.unwrap());
    let mut ghost = r.clone();
    ghost.id = r.id + 100;
    assert!(
        !arb::storage::rules::update(&db, ghost, "тест")
            .await
            .unwrap()
    );

    let h = arb::storage::rules_history::list(&db, None, 10)
        .await
        .unwrap();
    assert_eq!(
        h.len(),
        2,
        "две строки: создание и изменение; несуществующее — без строки"
    );
    // Новые первыми: изменение.
    assert_eq!(h[0]["rule_id"], r.id);
    assert_eq!(h[0]["by"], "тест");
    assert_eq!(h[0]["old"]["enabled"], true);
    assert_eq!(h[0]["new"]["enabled"], false);
    assert!(h[0]["at"].as_str().is_some_and(|s| !s.is_empty()));
    // Создание: старого нет.
    assert!(h[1]["old"].is_null());
    assert_eq!(h[1]["by"], "интерфейс");
    assert_eq!(h[1]["new"]["enabled"], true);

    let one = arb::storage::rules_history::list(&db, Some(r.id + 100), 10)
        .await
        .unwrap();
    assert!(one.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}
