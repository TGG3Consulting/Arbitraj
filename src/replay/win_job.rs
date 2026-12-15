//! Файл: replay/win_job.rs
//! Что делает: моменты окна ЧАСТЯМИ для параллельного расчёта (cycle_replay, задача «тяжёлые окна»). Части — по K
//! точек в порядке строк файла (часть p = точки p·K … (p+1)·K − 1; номер части не зависит от пути и числа потоков —
//! основа контрольных точек ckpt.rs). Стакан точки — потоково (win_scan.rs + win_walk.rs: файл не грузится в память);
//! если у какой-то запрашиваемой биржи время кадров в файле убывает — старый точный путь feed_window.rs of_window
//! (окно целиком в памяти), те же части. Момент точки — ровно как feed_window.rs (id «win:<окно>:<строка 8 цифр>»,
//! время точки, направление, цена DEX, стакан биржи или причина; время вне диапазона — Missing).
//! Точки обходятся по возрастанию времени (стакан двигается вперёд); точка ложится в буфер своей части; часть
//! уходит (emit), как только собраны все её точки. Строки файла пишутся по времени, поэтому части уходят почти по
//! порядку и в памяти — несколько частей, а не всё окно. Часть, уже записанная в контрольной точке (need = false), не
//! собирается (стакан всё равно двигается — он нужен следующим частям). Стакан точки — общий Arc (win_walk.rs
//! at_shared): точки с одним состоянием биржи не копируют уровни (14.12.2026).
//! 15.12.2026: второй проход — win_ck.rs (контрольная точка внутри окна); запасной путь feed_window.rs теперь читает
//! файл потоком (в памяти — разобранные кадры, без строк файла), стакан биржи с обратным временем — book_unsorted.rs.
//! Кто вызывает: replay/sched_src.rs, тесты.
//! От чего зависит: replay/{win_scan,win_ck,feed_window,moments}.rs, core/window.rs (WindowInfo).
//! Настройки: нет (K — флаг --part-points).

use std::path::Path;

use crate::core::window::WindowInfo;
use crate::core::window_at::Decode;

use super::moments::Moment;
use super::win_ck::Ck;

/// Сколько частей у n точек по k. Ошибок нет.
pub fn parts_of(n: usize, k: usize) -> usize {
    n.div_ceil(k.max(1))
}

/// Что делает: моменты окна частями без контрольной точки внутри окна (как window_ck с None). Ошибки: как window_ck.
pub fn window(
    dir: &Path,
    w: &WindowInfo,
    decode: Decode<'_>,
    k: usize,
    need: &dyn Fn(usize) -> bool,
    total: &mut dyn FnMut(usize, usize),
    emit: &mut dyn FnMut(usize, Vec<Moment>),
) -> Result<usize, String> {
    window_ck(dir, w, decode, k, need, total, emit, None)
}

/// Что делает: моменты окна частями (см. шапку). Принимает: папку windows, сводку окна, разбор кадров, K, нужна ли
/// часть (по номеру), отметку числа точек и частей (до первой части), приёмник (номер части, моменты; на каждую
/// нужную часть ровно раз), контрольную точку внутри окна (win_ck.rs). Возвращает: число точек окна. Ошибки: текст —
/// файл окна не открылся на втором проходе, запись снимка.
#[allow(clippy::too_many_arguments)]
pub fn window_ck(
    dir: &Path,
    w: &WindowInfo,
    decode: Decode<'_>,
    k: usize,
    need: &dyn Fn(usize) -> bool,
    total: &mut dyn FnMut(usize, usize),
    emit: &mut dyn FnMut(usize, Vec<Moment>),
    ck: Option<&Ck<'_>>,
) -> Result<usize, String> {
    let k = k.max(1);
    let path = dir.join(format!("{}.jsonl.zst", w.id));
    let scan = super::win_scan::scan(&path);
    let exact = match &scan {
        Err(_) => {
            // Файл не читается — как feed_window.rs of_window (один момент Missing или ничего).
            let ms = super::feed_window::of_window(dir, w, decode);
            let n = ms.len();
            total(n, parts_of(n, k));
            let mut it = ms.into_iter();
            for p in 0..parts_of(n, k) {
                let chunk: Vec<Moment> = it.by_ref().take(k).collect();
                if need(p) {
                    emit(p, chunk);
                }
            }
            return Ok(n);
        }
        Ok(s) => s.pts.iter().any(|p| s.unsorted.contains(p.cex())),
    };
    let pts = scan.map_err(|e| e.to_string())?.pts;
    let n = pts.len();
    let np = parts_of(n, k);
    total(n, np);
    let needed: Vec<bool> = (0..np).map(need).collect();
    super::win_ck::walk(&path, w, decode, k, &pts, &needed, emit, ck, exact)
}
