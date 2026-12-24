//! Файл: tests/dexdex_follow_readers_guard.rs
//! Что делает: сторож решения 570 (этап 2б DEX ↔ DEX; суд С-2б-4, П1; решение 620, П9): последователь вселенной ждёт, пока
//! читатели подписок рыночной ленты квитанций заберут логи блока (node/log_rx.rs — лог подтверждён, когда читатель вернулся
//! за следующим). Поэтому читатель подписки logs адаптера DEX — ПЕРЕНОСЧИК: LogRx::forward с замыканием, которое не ждёт (в
//! нём нет .await — это держит компилятор). Другого чтения у приёмника нет, кроме recv_own / try_recv_own — для лент без
//! счёта; они разрешены только файлам ALLOWED, с причиной. Имена методов единственные в адаптере — имя переменной читателя
//! не важно. Каждый файл, где открывается подписка (`conn.subscribe(`), — либо с переносчиком, либо в исключениях.
//! Кто вызывает: cargo test.
//! От чего зависит: исходники src/venues/bsc_dex (чтение текста). Моков нет.

use std::path::{Path, PathBuf};

/// Файлы-исключения и причина.
const ALLOWED: &[(&str, &str)] = &[
    ("connection.rs", "проверка подключения: подписка newHeads только по WebSocket (лента квитанций даёт только logs)"),
    ("connection_events.rs", "проверка подписки logs: соединение WebSocket (Conn::open), приёмник не читается"),
    ("universe_watch.rs", "читатель ленты вселенной (последователь или своя лента без бирж) — у неё счёта нет"),
    ("universe_wake.rs", "этап 2в: пробуждение спящих читает ленту вселенной (последователь или своя без бирж) — у неё счёта нет"),
];

/// Все .rs под `dir`. Ошибок нет (паника теста — каталог не читается).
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
fn market_feed_readers_are_forwarders() {
    let mut all = Vec::new();
    files(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/venues/bsc_dex")), &mut all);
    let (mut errors, mut forwarders, mut own) = (Vec::new(), 0, 0);
    for p in &all {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if name == "log_rx.rs" {
            continue;
        }
        let text = std::fs::read_to_string(p).unwrap();
        let waits = text.matches("recv_own(").count();
        own += waits;
        if ALLOWED.iter().any(|(f, _)| *f == name) {
            continue;
        }
        if waits > 0 {
            errors.push(format!("{}: recv_own читает подписку с ожиданием — нужен forward или причина в ALLOWED", p.display()));
        }
        let here = text.matches("rx.forward(").count();
        if text.contains("conn.subscribe(") && here == 0 {
            errors.push(format!("{}: подписка открывается, а переносчика нет — добавь или объясни в ALLOWED", p.display()));
        }
        forwarders += here;
    }
    assert!(errors.is_empty(), "читатели рыночной ленты:\n{}", errors.join("\n"));
    // Известные переносчики: pools/group.rs, created.rs, fee_watch.rs, ekubo_hub.rs, wallet/events.rs; с ожиданием читают
    // connection.rs, universe_watch.rs, universe_wake.rs.
    assert!(forwarders >= 5 && own >= 3, "сторож не нашёл читателей ({forwarders}, {own}) — поиск сломан");
}
