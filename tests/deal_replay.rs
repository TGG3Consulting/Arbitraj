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
