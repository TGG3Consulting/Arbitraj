//! Файл: tests/dexdex_follow_readers_guard.rs
//! Что делает: сторож решения 570 (этап 2б DEX ↔ DEX; суд С-2б-4, П1): последователь вселенной ждёт, пока читатели
//! подписок рыночной ленты квитанций заберут логи блока (node/log_rx.rs — лог подтверждён, когда читатель вернулся за
//! следующим). Поэтому каждый читатель подписки logs адаптера DEX — ПЕРЕНОСЧИК: цикл
//! `while let Some(x) = sub.rx.recv().await { … }` без `.await` в теле (переложил в свой канал — и сразу за
//! следующим). Ожидание в теле (запись в базу, запрос к узлу) задержало бы подтверждение и разбор вселенной.
//! Исключения — с причиной (ALLOWED). Каждый файл, где открывается подписка (`conn.subscribe(`), — либо с
//! переносчиком, либо в исключениях: новый читатель без проверки не пройдёт.
//! Кто вызывает: cargo test.
//! От чего зависит: исходники src/venues/bsc_dex (чтение текста). Моков нет.

use std::path::{Path, PathBuf};

/// Файлы-исключения и причина.
const ALLOWED: &[(&str, &str)] = &[
    ("connection.rs", "проверка подключения: подписка newHeads только по WebSocket (лента квитанций даёт только logs)"),
    ("connection_events.rs", "проверка подписки logs: соединение WebSocket (Conn::open), приёмник не читается"),
    ("universe_watch.rs", "читатель ленты вселенной (последователь или своя лента без бирж) — у неё счёта нет"),
    // Этап 7 (слияние 2б + 2в): подписка пробуждения спящих открывается на тех же Pools вселенной и тем же Link::open
    // (p.feed), что universe_watch.rs (pools/universe_live.rs:78, :83; universe_wake.rs:109) — лента вселенной.
    ("universe_wake.rs", "читатель ленты вселенной (те же Pools и Link, что universe_watch.rs) — у неё счёта нет"),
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

/// Тело блока, начатого строкой `i` (до парной закрывающей скобки). Ошибок нет.
fn body(lines: &[&str], i: usize) -> String {
    let (mut depth, mut out) = (0i32, String::new());
    for l in &lines[i..] {
        depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
        out.push_str(l);
        out.push('\n');
        if depth <= 0 {
            break;
        }
    }
    out
}

#[test]
fn market_feed_readers_are_forwarders() {
    let mut all = Vec::new();
    files(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/venues/bsc_dex")), &mut all);
    let (mut errors, mut forwarders) = (Vec::new(), 0);
    for p in &all {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if ALLOWED.iter().any(|(f, _)| *f == name) || name == "log_rx.rs" {
            continue;
        }
        let text = std::fs::read_to_string(p).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let mut here = 0;
        for (i, l) in lines.iter().enumerate() {
            if !(l.contains("sub.rx.recv(") || l.contains("sub.rx.try_recv(")) {
                continue;
            }
            let t = l.trim();
            if !(t.starts_with("while let Some(") && t.ends_with("= sub.rx.recv().await {")) {
                errors.push(format!("{}:{}: читатель подписки не в виде цикла-переносчика: {t}", p.display(), i + 1));
                continue;
            }
            let b = body(&lines, i);
            let inner = b.split_once('{').map(|x| x.1).unwrap_or_default();
            if inner.contains(".await") {
                errors.push(format!("{}:{}: в теле читателя подписки есть .await — он не переносчик", p.display(), i + 1));
            }
            here += 1;
        }
        if text.contains("conn.subscribe(") && here == 0 {
            errors.push(format!("{}: подписка открывается, а читателя-переносчика нет — добавь или объясни в ALLOWED", p.display()));
        }
        forwarders += here;
    }
    assert!(errors.is_empty(), "читатели рыночной ленты:\n{}", errors.join("\n"));
    // Известные переносчики: pools/group.rs, created.rs, fee_watch.rs, ekubo_hub.rs, wallet/events.rs.
    assert!(forwarders >= 5, "сторож не нашёл переносчиков ({forwarders}) — поиск сломан");
}
