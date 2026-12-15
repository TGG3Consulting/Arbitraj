//! Файл: bin/cycle_replay.rs
//! Что делает: этапы 5–7 полного цикла на записанных данных (решение владельца 04.12.2026, вариант А) — прогон
//! «до/после» по моментам решения записанных эпизодов и окон: пересчёт текущим кодом (costs::evaluate_with + подбор
//! объёма size_search::search, src/replay/) и сравнение двух прогонов.
//! Режимы:
//!   run --data <КОПИЯ папки данных: arb.sqlite, ledger.sqlite, episodes/, windows/> --out <файл.jsonl ВНЕ
//!       репозитория> [--net bsc|base|…|all] [--dir cex_dex|dex_cex|cex_cex|all]
//!       [--threads N|auto — потоков, по умолчанию 1; auto — ядер минус --cpu-reserve; результат тот же при любом N]
//!       [--mem-limit <ГБ> — лимит VmRSS: выше — работает один поток, пока память не спадёт; не падает]
//!       [--cpu-reserve N — ядер оставить другим процессам (и по загрузке машины — меньше потоков)]
//!       [--part-points K — точек в части тяжёлого окна, по умолчанию 256]
//!       [--checkpoint-dir <папка ВНЕ репозитория> — части результата по мере готовности; --resume — досчитать]
//!       [--ckpt-minutes N — снимок прохода тяжёлого окна раз в N минут (по умолчанию 10), --resume — с этого места]
//!       Прогресс — в stderr раз в 30 с (без сумм).
//!   compare <до.jsonl> <после.jsonl> — «совпало N / не совпало M / нет входа K» по сетям и направлениям, ID
//!       расхождений, без сумм; код выхода 1 при расхождении.
//! Базы открываются только на чтение (src/replay/db.rs). Временная база настроек на момент — в системной временной
//! папке (удаляется). Инструкция — docs/notes/cycle-replay.md.
//! Кто вызывает: человек или серверный ИИ (командная строка).
//! От чего зависит: arb::replay, адаптеры бирж (venues/*/tap.rs decode — разбор кадров окна, как Venue::decode_tap).
//! Настройки: модели — из истории настроек копии базы на момент. Распределитель памяти — mimalloc (см. GLOBAL).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use arb::core::types::{TapDecoded, VenueId};
use arb::gateway::tap::{TapData, TapStream};
use arb::replay::{compare, row, run};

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
        Some("run") => go(&args[1..]).await.map(|()| true),
        Some("compare") => cmp(&args[1..]),
        _ => Err("режим: run или compare (docs/notes/cycle-replay.md)".into()),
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

/// Что делает: «all» → None. Ошибок нет.
fn filter(v: Option<&str>) -> Option<String> {
    v.filter(|x| *x != "all").map(str::to_string)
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

/// Что делает: режим run. Принимает: аргументы после «run». Ошибки: текст (аргументы, базы, запись файла).
async fn go(a: &[String]) -> Result<(), String> {
    let data = PathBuf::from(opt(a, "--data").ok_or("нет --data")?);
    let out = PathBuf::from(opt(a, "--out").ok_or("нет --out")?);
    outside_repo(&out)?;
    let tmp = std::env::temp_dir().join(format!("cycle_replay_{}", std::process::id()));
    let mut o = run::Opts::new(data, tmp);
    o.net = filter(opt(a, "--net"));
    o.dir = filter(opt(a, "--dir"));
    let num = |name: &str, v: &str| {
        v.parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(format!("{name} {v}: нужно целое число больше 0"))
    };
    o.threads = match opt(a, "--threads") {
        None => 1,
        Some("auto") => 0,
        Some(t) => num("--threads", t)?,
    };
    if let Some(r) = opt(a, "--cpu-reserve") {
        o.cpu_reserve = r
            .parse()
            .map_err(|_| format!("--cpu-reserve {r}: нужно целое число"))?;
    }
    if let Some(m) = opt(a, "--mem-limit") {
        let gb: f64 = m
            .parse()
            .ok()
            .filter(|g: &f64| *g > 0.0)
            .ok_or(format!("--mem-limit {m}: нужно число ГБ больше 0"))?;
        o.mem_limit = Some((gb * 1024.0 * 1024.0 * 1024.0) as u64);
    }
    if let Some(k) = opt(a, "--part-points") {
        o.part_points = num("--part-points", k)?;
    }
    if let Some(c) = opt(a, "--checkpoint-dir") {
        let c = PathBuf::from(c);
        std::fs::create_dir_all(&c).map_err(|e| format!("{}: {e}", c.display()))?;
        outside_repo(&c.join("manifest.json"))?;
        o.ckpt = Some(c);
    }
    if let Some(m) = opt(a, "--ckpt-minutes") {
        o.ckpt_minutes = m
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .ok_or(format!("--ckpt-minutes {m}: нужно число минут не меньше 0"))?;
    }
    o.resume = a.iter().any(|x| x == "--resume");
    if o.resume && o.ckpt.is_none() {
        return Err("--resume без --checkpoint-dir".into());
    }
    let r = run::run_to(&o, &decode, &out).await?;
    let c = r.counts;
    // Без сумм: только счёт строк.
    println!(
        "строк: точно {}, приблизительно {}, нет входа {} → {} (ожиданий ресурсов {})",
        c.exact,
        c.approx,
        c.no_input,
        out.display(),
        r.waits
    );
    for s in &r.skipped {
        println!("не прочитано: {s}");
    }
    Ok(())
}

/// Что делает: режим compare. Принимает: два пути. Возвращает: true — всё совпало. Ошибки: текст (чтение, формат).
fn cmp(a: &[String]) -> Result<bool, String> {
    let [before, after] = a else {
        return Err("compare <до.jsonl> <после.jsonl>".into());
    };
    let read = |p: &String| {
        let t = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
        row::parse(&t).map_err(|e| format!("{p}: {e}"))
    };
    let c = compare::compare(&read(before)?, &read(after)?);
    print!("{}", c.text());
    Ok(c.equal())
}

/// Разбор кадра окна адаптером своей биржи (тот же код, что Venue::decode_tap). Ошибки: текст.
fn decode(v: &VenueId, s: TapStream, d: &TapData) -> Result<TapDecoded, String> {
    use arb::venues::{binance, bingx, bybit, gate, kucoin, mexc};
    let r = match v.0.as_str() {
        bingx::ctx::ID => bingx::tap::decode(s, d),
        mexc::ctx::ID => mexc::tap::decode(s, d),
        gate::ctx::ID => gate::tap::decode(s, d),
        bybit::ctx::ID => bybit::tap::decode(s, d),
        kucoin::ctx::ID => kucoin::tap::decode(s, d),
        binance::ctx::ID => binance::tap::decode(s, d),
        other => return Err(format!("у площадки {other} нет записи окон")),
    };
    r.map_err(|e| e.message)
}
