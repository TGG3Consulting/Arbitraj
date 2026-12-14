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
//! Кто вызывает: replay/sched.rs.
//! От чего зависит: replay/{win_scan,win_walk,feed_window,moments}.rs, core/window.rs (WindowInfo).
//! Настройки: нет (K — флаг --part-points).

use std::collections::BTreeMap;
use std::path::Path;

use crate::core::types::{Direction, VenueId};
use crate::core::window::WindowInfo;
use crate::core::window_at::Decode;

use super::moments::{Feed, Moment};

/// Сколько частей у n точек по k. Ошибок нет.
pub fn parts_of(n: usize, k: usize) -> usize {
    n.div_ceil(k.max(1))
}

/// Что делает: моменты окна частями (см. шапку). Принимает: папку windows, сводку окна, разбор кадров, K, нужна ли
/// часть (по номеру), приёмник (номер части, моменты; вызывается по мере готовности, на каждую нужную часть ровно
/// раз), отметку числа частей (вызывается до первой части). Возвращает: число точек окна. Ошибки: текст — файл
/// окна не открылся на втором проходе.
pub fn window(
    dir: &Path,
    w: &WindowInfo,
    decode: Decode<'_>,
    k: usize,
    need: &dyn Fn(usize) -> bool,
    total: &mut dyn FnMut(usize, usize),
    emit: &mut dyn FnMut(usize, Vec<Moment>),
) -> Result<usize, String> {
    let k = k.max(1);
    let path = dir.join(format!("{}.jsonl.zst", w.id));
    let scan = super::win_scan::scan(&path);
    let use_old = match &scan {
        Err(_) => true,
        Ok(s) => s.pts.iter().any(|p| s.unsorted.contains(p.cex())),
    };
    if use_old {
        // Файл не читается (один момент Missing или ничего) или порядок кадров не тот — старый точный путь.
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
    let pts = scan.map_err(|e| e.to_string())?.pts;
    let n = pts.len();
    let np = parts_of(n, k);
    total(n, np);
    let needed: Vec<bool> = (0..np).map(need).collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| pts[i].at.timestamp_nanos_opt());
    let queries: Vec<(VenueId, i64)> = order
        .iter()
        .filter_map(|&i| Some((pts[i].cex().clone(), pts[i].at.timestamp_nanos_opt()?)))
        .collect();
    let mut walk = super::win_walk::Stream::open(&path, &w.asset, decode, &queries)
        .map_err(|e| format!("файл окна {}: {e}", path.display()))?;
    let mut bufs: BTreeMap<usize, Vec<Moment>> = BTreeMap::new();
    for &i in &order {
        let p = &pts[i];
        let part = i / k;
        let book =
            p.at.timestamp_nanos_opt()
                .map(|ns| walk.at_shared(p.cex(), ns));
        if !needed[part] {
            continue;
        }
        let feed = match book {
            None => Feed::Missing("время точки вне диапазона".into()),
            Some(b) => {
                let mut books = BTreeMap::new();
                books.insert(p.cex().0.clone(), b);
                Feed::Point {
                    price: p.price,
                    dex: p.venue.0.clone(),
                    books,
                }
            }
        };
        let m = Moment {
            id: format!("win:{}:{:08}", w.id, p.row),
            t: p.at,
            dir: Direction {
                asset: w.asset.clone(),
                buy_on: p.buy_on.clone(),
                sell_on: p.sell_on.clone(),
            },
            feed,
        };
        let size = k.min(n - part * k);
        let b = bufs.entry(part).or_default();
        b.push(m);
        if b.len() == size {
            let ms = bufs.remove(&part).unwrap_or_default();
            emit(part, ms);
        }
    }
    Ok(n)
}
