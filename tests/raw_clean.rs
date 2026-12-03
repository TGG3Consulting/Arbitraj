//! Файл: tests/raw_clean.rs
//! Что делает: проверка уборки сырого журнала по сроку raw.keep_days (storage/raw_clean.rs pass) на настоящей
//! файловой системе: во временной папке создаются файлы с именами по формату storage/raw_log.rs
//! (<data-dir>/raw/<площадка>/<время начала, unix мс>.jsonl.zst). Проверки: удаляются только закрытые старше срока;
//! открытый файл записи (в списке открытых) не трогается, даже старый; чужие имена не трогаются; срок не задан —
//! ничего не удаляется. Данных площадок нет — только файлы.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::storage::raw_clean. Моков нет.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use arb::storage::raw_clean::pass;

const DAY_MS: i64 = 86_400_000;

/// Что делает: новая пустая временная папка теста (своя на каждый тест). Возвращает: путь. Ошибки: паника.
fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("arb_raw_clean_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// Что делает: создаёт файл площадки с именем по формату raw_log.rs. Возвращает: путь. Ошибки: паника.
fn file(dir: &Path, venue: &str, name: &str, bytes: usize) -> PathBuf {
    let d = dir.join(venue);
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(name);
    std::fs::write(&p, vec![7u8; bytes]).unwrap();
    p
}

#[test]
fn removes_only_closed_older_than_keep() {
    let tmp = tmp("keep");
    let dir = tmp.join("raw");
    let now: i64 = 1_764_720_000_000;
    let old_closed = file(
        &dir,
        "bingx",
        &format!("{}.jsonl.zst", now - 20 * DAY_MS),
        100,
    );
    let old_closed2 = file(
        &dir,
        "mexc",
        &format!("{}.jsonl.zst", now - 15 * DAY_MS),
        50,
    );
    let fresh = file(
        &dir,
        "bingx",
        &format!("{}.jsonl.zst", now - 13 * DAY_MS),
        30,
    );
    // Открытый файл записи: старше срока (площадка долго молчала, ротации не было) — всё равно не трогается.
    let open_old = file(
        &dir,
        "mexc",
        &format!("{}.jsonl.zst", now - 30 * DAY_MS),
        70,
    );
    let foreign = file(&dir, "bingx", "notes.txt", 10);
    let open = Mutex::new(HashSet::from([open_old.clone()]));

    let s = pass(&dir, Some(14), now, &open).unwrap().unwrap();
    assert_eq!(s.files, 2);
    assert_eq!(s.bytes, 150);
    assert!(s.errors.is_empty());
    assert!(!old_closed.exists() && !old_closed2.exists());
    assert!(fresh.exists() && open_old.exists() && foreign.exists());
}

#[test]
fn keep_not_set_removes_nothing() {
    let tmp = tmp("unset");
    let dir = tmp.join("raw");
    let now: i64 = 1_764_720_000_000;
    let old = file(
        &dir,
        "bsc_dex",
        &format!("{}.jsonl.zst", now - 365 * DAY_MS),
        10,
    );
    let open = Mutex::new(HashSet::new());
    assert_eq!(pass(&dir, None, now, &open).unwrap(), None);
    assert!(old.exists());
}

#[test]
fn no_raw_dir_is_empty_pass() {
    let tmp = tmp("nodir");
    let open = Mutex::new(HashSet::new());
    let s = pass(&tmp.join("raw"), Some(14), 0, &open).unwrap().unwrap();
    assert_eq!(s.files, 0);
}
