//! Файл: bin/raw_replay.rs
//! Что делает: решение владельца 04.12.2026 — прогон «до/после» по сырому журналу бирж: фильтр монет и появление
//! сигнала направлений биржа ↔ биржа тем же кодом адаптеров и ядра (src/replay/raw_*.rs), без живой сети.
//! Режим run: КОПИЯ папки raw и КОПИЯ базы настроек (только чтение) → JSON lines в файл ВНЕ репозитория.
//! Режим compare: два таких файла → «совпало N / не совпало M» и ключи расхождений без сумм; код выхода 1 при
//! расхождении.
//! Аргументы:
//!   run --raw <копия data/raw> --settings <копия arb.sqlite> --out <файл.jsonl> --venues bingx,mexc
//!       [--from <unix мс>] [--to <unix мс>]
//!   compare <до.jsonl> <после.jsonl> [--show <сколько ключей>]
//! Кто вызывает: человек или серверный ИИ; инструкция — docs/notes/raw-replay.md.
//! От чего зависит: replay/raw_run.rs, replay/raw_read.rs, replay/raw_settings.rs, replay/raw_cmp.rs.
//! Настройки: нет (настройки бота читаются из копии базы).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use arb::replay::{raw_cmp, raw_read::Merged, raw_run, raw_settings::Timeline};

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
        Some("run") => run(&args[1..]).await.map(|()| true),
        Some("compare") => compare(&args[1..]),
        _ => Err("режим: run или compare (docs/notes/raw-replay.md)".into()),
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

/// Что делает: отказ, если файл результата внутри git-репозитория. Ошибки: текст.
fn outside_repo(out: &Path) -> Result<(), String> {
    let dir = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let abs = dir
        .canonicalize()
        .map_err(|e| format!("папка {}: {e}", dir.display()))?;
    if abs.ancestors().any(|p| p.join(".git").exists()) {
        return Err(format!(
            "{} внутри git-репозитория — результат туда не пишем",
            out.display()
        ));
    }
    Ok(())
}

/// Что делает: режим run. Ошибки: текст (аргументы, файлы, настройки, запись).
async fn run(a: &[String]) -> Result<(), String> {
    let raw = PathBuf::from(opt(a, "--raw").ok_or("нет --raw")?);
    let settings = PathBuf::from(opt(a, "--settings").ok_or("нет --settings")?);
    let out = PathBuf::from(opt(a, "--out").ok_or("нет --out")?);
    let venues: Vec<String> = opt(a, "--venues")
        .ok_or("нет --venues")?
        .split(',')
        .map(str::to_string)
        .collect();
    let num = |n: &str| {
        opt(a, n)
            .map(|v| v.parse::<i64>().map_err(|e| format!("{n}: {e}")))
            .transpose()
    };
    let (from, to) = (num("--from")?, num("--to")?);
    outside_repo(&out)?;
    let feed = Merged::open(&raw, &venues, from, to)?;
    let tl = Timeline::open(&settings)?;
    let f = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let n = raw_run::run(feed, tl, Box::new(std::io::BufWriter::new(f)), &venues).await?;
    println!("строк журнала {n} → {}", out.display());
    Ok(())
}

/// Что делает: режим compare. Возвращает: true — всё совпало. Ошибки: чтение, формат.
fn compare(a: &[String]) -> Result<bool, String> {
    let (Some(before), Some(after)) = (a.first(), a.get(1)) else {
        return Err("compare <до.jsonl> <после.jsonl> [--show N]".into());
    };
    let show = opt(a, "--show").and_then(|s| s.parse().ok()).unwrap_or(50);
    let read = |p: &String| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"));
    let d = raw_cmp::compare(&read(before)?, &read(after)?)?;
    print!("{}", d.text(show));
    Ok(d.differ.is_empty())
}
