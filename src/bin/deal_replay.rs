//! Файл: bin/deal_replay.rs
//! Что делает: шаг 0 плана docs/notes/plan-networks-currency-2026-12-03.md — прогон «до/после» по записанным сделкам.
//! Режим run: файл учёта ядра (ledger.sqlite или его копия под любым именем) открывается только на чтение, каждая сделка (core_state kind='deal') прогоняется через
//! текущий код учёта (report/deal_replay.rs), результат — JSON lines в файл ВНЕ репозитория (там суммы).
//! Режим compare: два таких файла → «совпало N / не совпало M строк» и ID сделок с расхождением, без сумм; код
//! выхода 1 при расхождении.
//! Аргументы:
//!   run --db <файл учёта: копия ledger.sqlite, имя любое> --out <файл.jsonl> --default-net <сеть записей без сети>
//!       [--net <сеть>|all] (по умолчанию all)
//!   compare <до.jsonl> <после.jsonl>
//! Кто вызывает: человек или серверный ИИ (командная строка); инструкция — docs/notes/deal-replay.md.
//! От чего зависит: report/deal_replay.rs, report/deal_replay_cmp.rs, storage/ledger_db.rs (open_file_read_only).
//! Настройки: нет.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use arb::report::{deal_replay, deal_replay_cmp};

/// Распределитель памяти — mimalloc, как у бота (src/main.rs GLOBAL). Бинарь для Linux — статический musl
/// (.github/workflows/linux.yml), malloc musl держит одну общую блокировку на все потоки: на прогоне cycle_replay
/// сборки cf8db1eb (16 потоков) все рабочие потоки стояли в __lock/__unlock. mimalloc — своя куча у каждого потока.
/// Замер и выбор — docs/notes/cycle-replay.md «Распределитель памяти». Признак replay-sysalloc — встроенный malloc
/// (только для замера «до»).
#[cfg(not(feature = "replay-sysalloc"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]).map(|()| true),
        Some("compare") => compare(&args[1..]),
        _ => Err("режим: run или compare (docs/notes/deal-replay.md)".into()),
    };
    match res {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("Ошибка: {e}");
            ExitCode::from(2)
        }
    }
}

/// Что делает: значение именованного аргумента. Принимает: аргументы, имя. Ошибок нет (None — нет).
fn opt<'a>(a: &'a [String], name: &str) -> Option<&'a str> {
    a.iter()
        .position(|x| x == name)
        .and_then(|i| a.get(i + 1))
        .map(String::as_str)
}

/// Что делает: отказ, если файл результата внутри git-репозитория (суммы не должны попасть в репозиторий).
/// Принимает: путь файла. Ошибки: текст — путь внутри репозитория или папки нет.
fn outside_repo(out: &Path) -> Result<(), String> {
    let dir = out.parent().filter(|p| !p.as_os_str().is_empty());
    let dir = dir.unwrap_or(Path::new("."));
    let abs = dir
        .canonicalize()
        .map_err(|e| format!("папка {}: {e}", dir.display()))?;
    if abs.ancestors().any(|p| p.join(".git").exists()) {
        return Err(format!(
            "{} внутри git-репозитория — результат с суммами туда не пишем",
            out.display()
        ));
    }
    Ok(())
}

/// Что делает: режим run. Принимает: аргументы после «run». Ошибки: текст (аргументы, база, запись файла).
fn run(a: &[String]) -> Result<(), String> {
    let db_path = PathBuf::from(opt(a, "--db").ok_or("нет --db")?);
    let out = PathBuf::from(opt(a, "--out").ok_or("нет --out")?);
    let default_net =
        opt(a, "--default-net").ok_or("нет --default-net (у живой базы BSC — bsc)")?;
    let filter = match opt(a, "--net").unwrap_or("all") {
        "all" => None,
        n => Some(n),
    };
    if !db_path.is_file() {
        return Err(format!("базы {} нет", db_path.display()));
    }
    outside_repo(&out)?;
    // Ровно файл из --db (не ledger.sqlite рядом); нет core_state — отказ.
    let rows = deal_replay::read_file(&db_path)?;
    let mut text = String::new();
    let (mut kept, mut errors) = (0usize, 0usize);
    for (id, body) in &rows {
        if let Some(v) = deal_replay::row(id, body, default_net, filter) {
            errors += usize::from(v.get("error").is_some());
            kept += 1;
            text.push_str(&v.to_string());
            text.push('\n');
        }
    }
    std::fs::write(&out, text).map_err(|e| format!("{}: {e}", out.display()))?;
    // Без сумм: только счёт строк.
    println!(
        "сделок в базе {}, записано {kept} (не разобрано текущим кодом {errors}) → {}",
        rows.len(),
        out.display()
    );
    Ok(())
}

/// Что делает: режим compare. Принимает: два пути. Возвращает: true — всё совпало. Ошибки: текст (чтение, формат).
fn compare(a: &[String]) -> Result<bool, String> {
    let [before, after] = a else {
        return Err("compare <до.jsonl> <после.jsonl>".into());
    };
    let read = |p: &String| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"));
    let d = deal_replay_cmp::compare(&read(before)?, &read(after)?)?;
    print!("{}", d.text());
    Ok(d.equal())
}
