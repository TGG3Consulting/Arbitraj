//! Файл: replay/sched.rs
//! Что делает: планировщик прогона cycle_replay. Источники (эпизоды и окна) раздаются потокам по убыванию веса
//! (вес — сжатый размер файла; самые тяжёлые первыми, чтобы хвост прогона не ждал одно огромное окно). Поток, взявший
//! источник, — «производитель»: собирает моменты частями по K (win_job.rs; у окна стакан идёт потоково) и кладёт
//! части в общую очередь; части считают ВСЕ потоки (eval.rs) — тяжёлое окно считается параллельно. Очередь
//! ограничена (2 × потоков): полна — производитель считает часть сам (обратное давление, память не растёт). Перед
//! каждой задачей поток берёт слот ограничителя (gov.rs: память/CPU; минимум один поток работает всегда). Готовая
//! часть сразу пишется в контрольную точку (ckpt.rs) и не держится в памяти; все части источника — отметка «готов».
//! Расчёт точки зависит только от её момента (стакан момента уже собран), записанных расчётов и настроек на момент
//! (у каждого потока свой SettingsAt с теми же данными) — результат части не зависит от потока и порядка.
//! Обход источника и отметка «готов» — sched_src.rs.
//! Кто вызывает: replay/run.rs.
//! От чего зависит: replay/{ckpt,eval,gov,moments,progress,settings_at,win_job}.rs.
//! Настройки: нет.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::core::window_at::Decode;

use super::calcs::Index;
use super::ckpt;
use super::db::Data;
use super::gov::Gov;
use super::moments::Moment;
use super::progress::Progress;
use super::row::Row;
use super::sched_src::{Shared, produce, settle};

/// Источник: эпизод или окно (номер в Data), id, имя в папке контрольных точек, сжатых байт.
pub struct Src {
    pub episode: bool,
    pub i: usize,
    pub id: String,
    pub name: String,
    pub bytes: u64,
}

/// Всё общее для потоков.
pub struct Pool<'a> {
    pub data: &'a Data,
    pub idx: Index<'a>,
    pub decode: Decode<'a>,
    pub srcs: Vec<Src>,
    /// Номера источников к расчёту, по убыванию веса.
    pub todo: Vec<usize>,
    pub ck: PathBuf,
    pub tmp: PathBuf,
    pub k: usize,
    pub keep: &'a (dyn Fn(&Row) -> bool + Sync),
    pub gov: &'a Gov,
    pub prog: &'a Progress,
    pub ep_dir: PathBuf,
    pub win_dir: PathBuf,
    /// Период контрольной точки внутри окна (win_ck.rs).
    pub ck_every: Duration,
}

/// Что делает: прогон всех источников todo (см. шапку). Принимает: пул, потоков. Ошибки: текст первой ошибки потока.
pub fn run(p: &Pool<'_>, threads: usize) -> Result<(), String> {
    let sh = Shared::default();
    let res: Vec<Result<(), String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..threads.max(1))
            .map(|k| {
                let sh = &sh;
                sc.spawn(move || {
                    let r = worker(p, sh, k, threads.max(1));
                    if let Err(e) = &r {
                        sh.err
                            .lock()
                            .unwrap_or_else(|x| x.into_inner())
                            .get_or_insert(e.clone());
                    }
                    sh.cv.notify_all();
                    r
                })
            })
            .collect();
        hs.into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("поток прогона упал".into()))
            })
            .collect()
    });
    res.into_iter()
        .collect::<Result<Vec<()>, String>>()
        .map(|_| ())
}

/// Один поток: части из очереди, иначе следующий источник; конец — источников нет, очередь пуста, никто не обходит.
fn worker(p: &Pool<'_>, sh: &Shared, k: usize, n: usize) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("поток {k}: {e}"))?;
    let mut sa = super::settings_at::SettingsAt::new(
        p.data.settings.clone(),
        p.data.history.clone(),
        p.tmp.join(format!("t{k}")),
    )?
    .new_base(p.data.new_base)?;
    let mut eval = |src: usize, part: usize, ms: Vec<Moment>| -> Result<(), String> {
        let rows: Vec<Row> = rt.block_on(async {
            let mut rows = vec![];
            for m in &ms {
                let r = super::eval::one(m, &p.idx, &mut sa).await;
                if (p.keep)(&r) {
                    rows.push(r);
                }
            }
            rows
        });
        let info = ckpt::write_part(&ckpt::part_path(&p.ck, &p.srcs[src].name, part), rows)?;
        p.prog.part(src, ms.len(), info.rows as usize);
        settle(p, sh, src, |t| {
            t.pending -= 1;
            t.rows += info.rows;
        })
    };
    let res = loop {
        if sh.err.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            break Ok(());
        }
        let slot = p.gov.admit();
        let job = sh.q.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        if let Some((src, part, ms)) = job {
            sh.cv.notify_all();
            if let Err(e) = eval(src, part, ms) {
                break Err(e);
            }
            continue;
        }
        let i = sh.next.fetch_add(1, Ordering::SeqCst);
        if let Some(&src) = p.todo.get(i) {
            sh.inflight.fetch_add(1, Ordering::SeqCst);
            let r = produce(p, sh, src, slot, n, &mut eval);
            sh.inflight.fetch_sub(1, Ordering::SeqCst);
            sh.cv.notify_all();
            match r {
                Ok(()) => continue,
                Err(e) => break Err(e),
            }
        }
        drop(slot);
        let g = sh.q.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_empty() && sh.inflight.load(Ordering::SeqCst) == 0 {
            break Ok(());
        }
        drop(sh.cv.wait_timeout(g, Duration::from_millis(100)));
    };
    sa.close();
    res
}
