//! Файл: tests/return_depth_guard_682.rs
//! Что делает: сторож порядка в исходниках, решение 682 — сверка соседей стоит между выбором цели и записью «перевод», и ожиданий
//! между ними нет; отметка пересчёта в учёт и в алерты не попадает; имён площадок в новом коде нет.
//! Кто вызывает: cargo test. От чего зависит: файлы проекта. Моков нет.

/// Код файла ядра без строк-комментариев.
fn code(name: &str) -> String {
    let path = format!("{}/src/core/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

fn at(s: &str, what: &str) -> usize {
    assert_eq!(s.matches(what).count(), 1, "«{what}» — ровно одно место");
    s.find(what).unwrap()
}

#[test]
fn nothing_waits_between_the_check_and_the_transfer_record() {
    let s = code("relay.rs");
    let check = at(&s, "return_again::rival(");
    let step = at(&s, "deal.step = Step::Transfer;");
    assert!(at(&s, "relay_part_target::parts(") < check && check < step);
    let gap = &s[check..step];
    // Единственное ожидание — уход на пересчёт.
    assert_eq!(gap.matches(".await").count(), 1, "{gap}");
    assert!(gap.contains("return super::return_again::recount(core, deal, &to, &who, profit_first).await;"));
}

#[test]
fn the_mark_stays_with_the_task() {
    assert_eq!(code("ledger.rs").matches("stored.recounted = false;").count(), 1);
    assert_eq!(code("manual.rs").matches("deal.recounted = false;").count(), 3);
    assert_eq!(code("return_again.rs").matches("deal.recounted = true;").count(), 1);
}

#[test]
fn new_files_name_no_venue_and_stay_small() {
    for file in ["return_depth.rs", "return_again.rs"] {
        let text = code(file).to_lowercase();
        for x in ["mexc", "gate\"", "bingx", "binance", "bsc_dex", "unwrap()"] {
            assert!(!text.contains(x), "{file}: {x}");
        }
        let path = format!("{}/src/core/{file}", env!("CARGO_MANIFEST_DIR"));
        assert!(std::fs::read_to_string(path).unwrap().lines().count() <= 200, "{file}");
    }
}
