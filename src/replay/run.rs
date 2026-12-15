//! Файл: replay/run.rs
//! Что делает: этап 7, режим run — прогон по КОПИИ папки данных бота: <data>/arb.sqlite и <data>/ledger.sqlite (только
//! чтение, db.rs), <data>/episodes/*.jsonl.zst (moments.rs), <data>/windows/*.jsonl.zst (win_job.rs). Каждый
//! момент — строка (eval.rs); фильтры по сети и виду направления; итоговый файл — строки по id.
//! Масштаб (задача «прогон n1 > 2 суток»): источники — по убыванию веса, тяжёлое окно — частями на все потоки
//! (sched.rs), стакан окна — потоково (win_walk.rs), ресурсы — адаптивно (gov.rs: --threads auto, --mem-limit,
//! --cpu-reserve), результат — сразу в контрольные точки (ckpt.rs: --checkpoint-dir, --resume), итоговый файл —
//! сборкой из частей (assemble.rs) байт в байт тот же при любом числе потоков, порядке и продолжении.
//! Без --checkpoint-dir контрольные точки — во временной папке tmp (удаляется в конце).
//! Временная база настроек на момент — в tmp, у каждого потока своя подпапка (удаляется в конце).
//! Кто вызывает: src/bin/cycle_replay.rs, тесты (tests/cycle_replay.rs, tests/replay_scale.rs).
//! От чего зависит: replay/{db,calcs,sched,ckpt,assemble,gov,progress,row}.rs, core/window_at.rs (Decode).
//! Настройки: на момент — settings_at.rs.

use std::path::{Path, PathBuf};

use crate::core::window_at::Decode;

use super::assemble::Counts;
use super::row::Row;
use super::sched::{Pool, Src};

/// Параметры прогона.
pub struct Opts {
    /// Копия папки данных бота.
    pub data: PathBuf,
    /// Сеть (bsc, base …); None — все.
    pub net: Option<String>,
    /// Вид направления (cex_dex, dex_cex, cex_cex); None — все.
    pub dir: Option<String>,
    /// Папка временных файлов (вне папки данных).
    pub tmp: PathBuf,
    /// Потоков разбора; 0 — авто: ядер машины − cpu_reserve (не меньше 1).
    pub threads: usize,
    /// Лимит памяти процесса (VmRSS), байт; None — без лимита.
    pub mem_limit: Option<u64>,
    /// Запас ядер для других процессов (бот, узел).
    pub cpu_reserve: usize,
    /// Точек в части (K); 0 считается как 1.
    pub part_points: usize,
    /// Папка контрольных точек; None — временная.
    pub ckpt: Option<PathBuf>,
    /// Досчитать только недостающее в ckpt.
    pub resume: bool,
    /// Контрольная точка внутри окна — раз в столько минут (win_ck.rs).
    pub ckpt_minutes: f64,
}

impl Opts {
    /// Что делает: параметры по умолчанию для данных и временной папки (1 поток, без лимитов, K = 256, без
    /// контрольных точек). Ошибок нет.
    pub fn new(data: PathBuf, tmp: PathBuf) -> Opts {
        Opts {
            data,
            net: None,
            dir: None,
            tmp,
            threads: 1,
            mem_limit: None,
            cpu_reserve: 0,
            part_points: 256,
            ckpt: None,
            resume: false,
            ckpt_minutes: 10.0,
        }
    }
}

/// Итог прогона в памяти (для тестов): строки по id и что не прочиталось в базах.
pub struct Out {
    pub rows: Vec<Row>,
    pub skipped: Vec<String>,
}

/// Итог прогона в файл: счёт категорий, что не прочиталось, сколько раз ждали ресурсов.
pub struct Done {
    pub counts: Counts,
    pub skipped: Vec<String>,
    pub waits: u64,
}

/// Что делает: потоков при «авто». Принимает: запас ядер. Ошибок нет.
pub fn auto_threads(reserve: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.saturating_sub(reserve).max(1)
}

/// Что делает: прогон в файл out (см. шапку). Принимает: параметры, разбор кадров, путь результата.
/// Ошибки: текст — базы, контрольные точки (папка не пуста без --resume, другие параметры), потоки, запись.
pub async fn run_to(o: &Opts, decode: Decode<'_>, out: &Path) -> Result<Done, String> {
    let arb = super::db::open_ro(&o.data.join("arb.sqlite"), "episodes")?;
    let ledger = super::db::open_ro(&o.data.join("ledger.sqlite"), "core_state")?;
    let data = super::db::load(&arb, &ledger)?;
    drop((arb, ledger));
    let (ep_dir, win_dir) = (o.data.join("episodes"), o.data.join("windows"));
    let size = |p: PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
    let mut srcs: Vec<Src> = vec![];
    for (i, e) in data.episodes.iter().enumerate() {
        let bytes = size(ep_dir.join(format!("{}.jsonl.zst", e.id)));
        srcs.push(Src {
            episode: true,
            i,
            id: format!("ep:{}", e.id),
            name: super::ckpt::name(&format!("ep:{}", e.id)),
            bytes,
        });
    }
    for (i, w) in data.windows.iter().enumerate() {
        let bytes = size(win_dir.join(format!("{}.jsonl.zst", w.id)));
        srcs.push(Src {
            episode: false,
            i,
            id: format!("win:{}", w.id),
            name: super::ckpt::name(&format!("win:{}", w.id)),
            bytes,
        });
    }
    let k = o.part_points.max(1);
    let ck = o.ckpt.clone().unwrap_or_else(|| o.tmp.join("ck"));
    let manifest = serde_json::json!({"v": 1, "net": o.net, "dir": o.dir, "part_points": k, "sources": srcs.len()});
    let _ = std::fs::remove_dir_all(o.tmp.join("ck"));
    super::ckpt::prepare(&ck, &manifest, o.resume)?;
    let threads = if o.threads == 0 {
        auto_threads(o.cpu_reserve)
    } else {
        o.threads
    };
    let gov = super::gov::Gov::new(threads, o.mem_limit, o.cpu_reserve);
    let total: u64 = srcs.iter().map(|s| s.bytes).sum();
    let prog = super::progress::Progress::new(data.episodes.len(), data.windows.len(), total);
    // Уже готовые источники (--resume): отметка есть, все части целы.
    let mut todo = vec![];
    for (n, s) in srcs.iter().enumerate() {
        let ready =
            super::ckpt::read_done(&super::ckpt::done_path(&ck, &s.name)).is_some_and(|d| {
                d.id == s.id
                    && (0..d.parts).all(|p| {
                        super::ckpt::check_part(&super::ckpt::part_path(&ck, &s.name, p)).is_some()
                    })
            });
        if ready {
            prog.done(n, s.episode, s.bytes);
        } else {
            todo.push(n);
        }
    }
    todo.sort_by_key(|&n| (std::cmp::Reverse(srcs[n].bytes), n));
    let keep = |r: &Row| {
        o.net.as_ref().is_none_or(|n| &r.net == n) && o.dir.as_ref().is_none_or(|d| &r.dir == d)
    };
    let pool = Pool {
        data: &data,
        idx: super::calcs::Index::new(&data.calcs),
        decode,
        srcs,
        todo,
        ck: ck.clone(),
        tmp: o.tmp.clone(),
        k,
        keep: &keep,
        gov: &gov,
        prog: &prog,
        ep_dir,
        win_dir,
        ck_every: std::time::Duration::from_secs_f64(o.ckpt_minutes * 60.0),
    };
    let res = std::thread::scope(|sc| {
        let _tick = prog.start(sc, &gov);
        super::sched::run(&pool, threads)
    });
    let counts = res.and_then(|()| super::assemble::assemble(&ck, &pool.srcs, out));
    let _ = std::fs::remove_dir_all(&o.tmp);
    Ok(Done {
        counts: counts?,
        skipped: data.skipped.clone(),
        waits: gov.waits.load(std::sync::atomic::Ordering::Relaxed),
    })
}

/// Что делает: прогон со строками в памяти (тесты; файл — во временной папке рядом с tmp). Принимает: параметры,
/// разбор кадров. Возвращает: Out. Ошибки: как run_to и чтение файла.
pub async fn run(o: &Opts, decode: Decode<'_>) -> Result<Out, String> {
    let out = o.tmp.with_extension("out.jsonl");
    let d = run_to(o, decode, &out).await?;
    let text = std::fs::read_to_string(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let _ = std::fs::remove_file(&out);
    Ok(Out {
        rows: super::row::parse(&text)?,
        skipped: d.skipped,
    })
}
