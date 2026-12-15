//! Файл: replay/sched_src.rs
//! Что делает: часть планировщика sched.rs — общее состояние потоков (очередь частей, учёт источников) и обход одного
//! источника: эпизод — моменты moments.rs частями по K; окно — win_job.rs (стакан потоково). Часть, уже целая в
//! контрольной точке (--resume), не собирается и не считается. Каждая часть — в очередь (2 × потоков), а при полной
//! очереди производитель считает её сам; между частями производитель снова берёт слот ограничителя gov.rs. Когда
//! источник обойдён и все его части записаны — отметка «готов» (ckpt.rs Done) и прогресс.
//! Кто вызывает: replay/sched.rs.
//! От чего зависит: replay/{ckpt,gov,moments,progress,win_job}.rs.
//! Настройки: нет.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicUsize;
use std::sync::{Condvar, Mutex};

use super::ckpt;
use super::moments::Moment;
use super::sched::Pool;

/// Учёт источника в работе: обойдён ли, частей в расчёте, строк.
#[derive(Default)]
pub(super) struct Track {
    pub(super) walked: bool,
    pub(super) parts: usize,
    pub(super) pending: usize,
    pub(super) rows: u64,
}

/// Общее состояние потоков.
#[derive(Default)]
pub(super) struct Shared {
    pub(super) q: Mutex<VecDeque<(usize, usize, Vec<Moment>)>>,
    pub(super) cv: Condvar,
    pub(super) next: AtomicUsize,
    pub(super) inflight: AtomicUsize,
    pub(super) track: Mutex<HashMap<usize, Track>>,
    pub(super) err: Mutex<Option<String>>,
}

/// Обход источника: части — в очередь (или сам, если очередь полна). Ошибки: текст (файл окна, запись части).
pub(super) fn produce<'b>(
    p: &Pool<'b>,
    sh: &Shared,
    src: usize,
    slot: super::gov::Slot<'b>,
    n: usize,
    eval: &mut dyn FnMut(usize, usize, Vec<Moment>) -> Result<(), String>,
) -> Result<(), String> {
    let s = &p.srcs[src];
    sh.track
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(src, Track::default());
    let skipped = Cell::new(0u64);
    let need = |part: usize| match ckpt::check_part(&ckpt::part_path(&p.ck, &s.name, part)) {
        Some(info) => {
            skipped.set(skipped.get() + info.rows);
            false
        }
        None => true,
    };
    let mut slot = Some(slot);
    let mut err: Option<String> = None;
    let mut total = |pts: usize, parts: usize| {
        p.prog.begin(src, &s.id, s.bytes, pts);
        let mut tr = sh.track.lock().unwrap_or_else(|e| e.into_inner());
        tr.entry(src).or_default().parts = parts;
    };
    let mut emit = |part: usize, ms: Vec<Moment>| {
        if err.is_some() {
            return;
        }
        sh.track
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(src)
            .or_default()
            .pending += 1;
        let mut q = sh.q.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < 2 * n {
            q.push_back((src, part, ms));
            drop(q);
            sh.cv.notify_all();
        } else {
            drop(q);
            if let Err(e) = eval(src, part, ms) {
                err = Some(e);
            }
        }
        // Между частями — снова через ограничитель (при нехватке памяти обход тоже ждёт).
        drop(slot.take());
        slot = Some(p.gov.admit());
    };
    if s.episode {
        let ms = super::moments::of_episode(&p.ep_dir, &p.data.episodes[s.i]);
        let np = super::win_job::parts_of(ms.len(), p.k);
        total(ms.len(), np);
        let mut it = ms.into_iter();
        for part in 0..np {
            let chunk: Vec<Moment> = it.by_ref().take(p.k).collect();
            if need(part) {
                emit(part, chunk);
            }
        }
    } else {
        let w = &p.data.windows[s.i];
        let ck = super::win_ck::Ck {
            dir: &p.ck,
            name: &s.name,
            every: p.ck_every,
        };
        super::win_job::window_ck(
            &p.win_dir,
            w,
            p.decode,
            p.k,
            &need,
            &mut total,
            &mut emit,
            Some(&ck),
        )?;
    }
    if let Some(e) = err {
        return Err(e);
    }
    settle(p, sh, src, |t| {
        t.walked = true;
        t.rows += skipped.get();
    })
}

/// Изменить учёт источника; обойдён и частей в расчёте нет — отметка «готов» и прогресс. Ошибки: текст записи.
pub(super) fn settle(
    p: &Pool<'_>,
    sh: &Shared,
    src: usize,
    f: impl FnOnce(&mut Track),
) -> Result<(), String> {
    let mut tr = sh.track.lock().unwrap_or_else(|e| e.into_inner());
    let t = tr.entry(src).or_default();
    f(t);
    if !(t.walked && t.pending == 0) {
        return Ok(());
    }
    let t = tr.remove(&src).unwrap_or_default();
    drop(tr);
    let s = &p.srcs[src];
    let d = ckpt::Done {
        id: s.id.clone(),
        parts: t.parts,
        rows: t.rows,
    };
    let body = serde_json::to_string(&d).map_err(|e| e.to_string())?;
    ckpt::write_atomic(&ckpt::done_path(&p.ck, &s.name), body.as_bytes())?;
    p.prog.done(src, s.episode, s.bytes);
    Ok(())
}
