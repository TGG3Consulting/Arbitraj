//! Файл: tests/deal_replay.rs
//! Что делает: проверка прогона «до/после» (шаг 0 плана сетей, report/deal_replay.rs, report/deal_replay_cmp.rs) на
//! реально записанных строках сделок живого бота. Базы-фикстуры с сделками в репозитории нет (суммы прибыли в репозиторий
//! не кладём), поэтому: (1) выгрузка — не полные записи учёта (нет plan) — значит, каждая строка должна дать строку с
//! «error», а не потеряться, и войти в любой фильтр сети; (2) сравнение: файл сам с собой — всё совпало; строка
//! убрана или изменена — её ID в расхождении; в тексте итога нет сумм.
//! Записи: tests/data/sigma_windows_2026-11-16/deals_sell_on_cex.jsonl (выгрузка живого бота 16.11.2026).
//! Кто вызывает: cargo test. От чего зависит: arb::report::{deal_replay, deal_replay_cmp}.

use arb::report::{deal_replay, deal_replay_cmp};
use serde_json::Value;

const DEALS: &str = "tests/data/sigma_windows_2026-11-16/deals_sell_on_cex.jsonl";

/// Строки записи. Паника — файла нет.
fn lines() -> Vec<String> {
    std::fs::read_to_string(DEALS)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn unreadable_records_are_kept_as_errors_in_any_net() {
    for line in lines() {
        let v: Value = serde_json::from_str(&line).unwrap();
        let id = v["id"].as_str().unwrap();
        for filter in [None, Some("bsc"), Some("base")] {
            let r =
                deal_replay::row(id, &line, "bsc", filter).expect("ошибка не отфильтровывается");
            assert_eq!(r["id"], id);
            assert_eq!(r["net"], "?");
            assert!(r["error"].as_str().unwrap().starts_with("Deal:"), "{id}");
        }
    }
}

#[test]
fn compare_same_removed_changed() {
    let all = lines();
    let text = all.join("\n");
    let d = deal_replay_cmp::compare(&text, &text).unwrap();
    assert!(d.equal());
    assert_eq!(d.same, all.len());

    let first: Value = serde_json::from_str(&all[0]).unwrap();
    let first_id = first["id"].as_str().unwrap().to_string();
    let mut second: Value = serde_json::from_str(&all[1]).unwrap();
    let second_id = second["id"].as_str().unwrap().to_string();
    second["step"] = Value::String(format!("{}-изменено", second["step"].as_str().unwrap()));
    let mut after: Vec<String> = all[2..].to_vec();
    after.push(second.to_string());
    let d = deal_replay_cmp::compare(&text, &after.join("\n")).unwrap();
    assert!(!d.equal());
    assert_eq!(d.same, all.len() - 2);
    assert_eq!(d.changed, vec![second_id]);
    assert_eq!(d.only_before, vec![first_id]);
    assert!(d.only_after.is_empty());
    let out = d.text();
    assert!(out.starts_with("совпало 96 / не совпало 2 строк"));
    // Без сумм: в итоге нет ни одной суммы из записи.
    assert!(!out.contains("149.8868206"));
}

#[test]
fn net_filter_rule() {
    assert!(deal_replay::net_pass("bsc", None));
    assert!(deal_replay::net_pass("bsc", Some("bsc")));
    assert!(!deal_replay::net_pass("bsc", Some("base")));
}

/// Файл учёта по реальной схеме бота (ledger_db::schema) с первыми n сделками выгрузки и одной записью другого вида.
fn ledger_with(path: &std::path::Path, n: usize) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(arb::storage::ledger_db::schema()).unwrap();
    for line in lines().into_iter().take(n) {
        let v: Value = serde_json::from_str(&line).unwrap();
        c.execute(
            "INSERT INTO core_state(kind,id,body,updated_at) VALUES('deal',?1,?2,'t')",
            rusqlite::params![v["id"].as_str().unwrap(), line],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO core_state(kind,id,body,updated_at) VALUES('transfer','x','{}','t')",
        [],
    )
    .unwrap();
}

/// Дефект 03.12.2026: --db ledger-a646.sqlite читал ledger.sqlite из той же папки. Теперь — ровно указанный файл.
#[test]
fn reads_exactly_the_given_file() {
    let dir = std::env::temp_dir().join(format!("deal_replay_file_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let near = dir.join("ledger.sqlite");
    let named = dir.join("ledger-a646.sqlite");
    ledger_with(&near, 3);
    ledger_with(&named, 7);

    let rows = deal_replay::read_file(&named).unwrap();
    assert_eq!(
        rows.len(),
        7,
        "читается указанный файл, а не ledger.sqlite рядом"
    );
    assert_eq!(deal_replay::read_file(&near).unwrap().len(), 3);
    let mut ids: Vec<String> = lines()
        .iter()
        .take(7)
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    ids.sort();
    assert_eq!(rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(), ids);

    // Только чтение: файл не изменился.
    let before = std::fs::read(&named).unwrap();
    deal_replay::read_file(&named).unwrap();
    assert_eq!(std::fs::read(&named).unwrap(), before);

    // Нет таблицы core_state — явный отказ.
    let other = dir.join("arb.sqlite");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE meta(k TEXT)")
        .unwrap();
    let e = deal_replay::read_file(&other).unwrap_err();
    assert!(e.contains("core_state"), "{e}");
    // Файла нет — ошибка, а не пустая база.
    assert!(deal_replay::read_file(&dir.join("нет.sqlite")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
