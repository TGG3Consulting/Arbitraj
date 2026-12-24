//! Файл: tests/queue_sign_622.rs
//! Что делает: сторож решения 622 (К25, хвост решения 502) по исходникам: каждое взятие очереди кошелька в адаптере DEX
//! подписано операцией (Nonces::acquire_as) — в строке «кто держит очередь» журнала wallet.queue_lock_wait не бывает
//! «операция не указана». acquire (подпись «обмен KyberSwap») в рабочем коде зовёт одно место — venue.rs trade_logs: его
//! тело держит сторож 579 (tests/nocex_579_guard.rs).
//! Кто вызывает: cargo test. От чего зависит: исходники src/venues (чтение файлов). Моков нет.

use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_queue_place_is_signed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/venues");
    let mut all = Vec::new();
    files(&root, &mut all);
    let (mut signed, mut bare) = (0, Vec::new());
    for p in all.iter().filter(|p| !p.file_name().unwrap().to_string_lossy().ends_with("tests.rs")) {
        let text = std::fs::read_to_string(p).unwrap();
        signed += text.matches("nonces.acquire_as(").count();
        for _ in text.matches("nonces.acquire(") {
            bare.push(p.strip_prefix(&root).unwrap().display().to_string());
        }
    }
    assert_eq!(bare, ["bsc_dex/venue.rs"], "очередь взята без своей подписи операции");
    assert!(signed >= 30, "подписанных мест {signed} — поиск сломан");
}
