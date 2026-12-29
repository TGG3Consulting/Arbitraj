//! Файл: replay/win_ck.rs
//! Что делает: второй проход окна (потоковый стакан win_walk.rs по точкам в порядке времени, моменты — частями по K) с
//! КОНТРОЛЬНОЙ ТОЧКОЙ ВНУТРИ окна (15.12.2026): раз в --ckpt-minutes снимок прохода (walk_save.rs: позиция в файле,
//! стаканы бирж) + номер следующей точки + стаканы точек недособранных частей. Снимок пишется на диск (атомарно,
//! «<источник>.walk.json») только когда все части, отданные до снимка, уже записаны (check_part) — иначе после обрыва
//! их было бы не досчитать; до тех пор снимок ждёт в памяти. --resume: снимок есть и сходится (id окна, K, точек; у
//! каждой нужной части, начатой до снимка, сохранены все её начатые точки) — проход с этого места, иначе с начала.
//! Результат тот же: стакан точки — функция кадров до её момента, проход восстановлен точно (walk_save.rs).
//! Кто вызывает: replay/win_job.rs.
//! От чего зависит: replay/{win_walk,walk_save,win_scan,ckpt,moments}.rs.
//! Настройки: --ckpt-minutes (cycle_replay; по умолчанию 10).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core::types::{Direction, OrderBook, VenueId};
use crate::core::window::WindowInfo;
use crate::core::window_at::Decode;

use super::moments::{Feed, Moment};
use super::win_scan::Pt;
use super::win_src::Src;

/// Куда и как часто сохранять: папка контрольных точек, имя источника, период.
pub struct Ck<'c> {
    pub dir: &'c Path,
    pub name: &'c str,
    pub every: Duration,
}

type Book = Option<Result<OrderBook, String>>;
/// Стакан точки в памяти (общий с соседними точками, как win_walk.rs at_shared).
type Shared = Option<Result<Arc<OrderBook>, String>>;

#[derive(Serialize, Deserialize)]
struct Save {
    id: String,
    k: usize,
    n: usize,
    /// Следующая точка (номер в порядке времени).
    j: usize,
    walk: super::walk_save::StreamSave,
    bufs: Vec<(usize, Vec<(usize, Book)>)>,
}

/// Что делает: проход (см. шапку). Принимает: файл окна, окно, разбор, K, точки, нужные части, приёмник, куда
/// сохранять. Возвращает: число точек. Ошибки: текст — файл окна, запись снимка.
#[allow(clippy::too_many_arguments)]
pub fn walk(
    path: &Path,
    w: &WindowInfo,
    decode: Decode<'_>,
    k: usize,
    pts: &[Pt],
    needed: &[bool],
    emit: &mut dyn FnMut(usize, Vec<Moment>),
    ck: Option<&Ck<'_>>,
    exact: bool,
) -> Result<usize, String> {
    let n = pts.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| pts[i].at.timestamp_nanos_opt());
    let queries: Vec<(VenueId, i64)> = order
        .iter()
        .filter_map(|&i| Some((pts[i].cex().clone(), pts[i].at.timestamp_nanos_opt()?)))
        .collect();
    let file = |e: std::io::Error| format!("файл окна {}: {e}", path.display());
    let wpath = ck.map(|c| c.dir.join(format!("{}.walk.json", c.name)));
    let saved: Option<Save> = wpath
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|s: &Save| s.id == w.id && s.k == k && s.n == n && fits(s, &order, k, needed));
    let mut bufs: BTreeMap<usize, Vec<(usize, Shared)>> = BTreeMap::new();
    let (mut walk, j0) = match &saved {
        _ if exact => (Src::exact(path, &w.asset, decode).map_err(file)?, 0),
        Some(s) => {
            let arc = |b: &Book| b.clone().map(|r| r.map(Arc::new));
            bufs = s
                .bufs
                .iter()
                .map(|(p, v)| (*p, v.iter().map(|(i, b)| (*i, arc(b))).collect()))
                .collect();
            let st = super::walk_save::resume(path, &w.asset, decode, &queries, &s.walk);
            (Src::S(st.map_err(file)?), s.j)
        }
        None => {
            let st = super::win_walk::Stream::open(path, &w.asset, decode, &queries);
            (Src::S(st.map_err(file)?), 0)
        }
    };
    let mut last = Instant::now();
    let mut since: Vec<usize> = vec![];
    let mut held: Option<(String, Vec<usize>)> = None;
    let mut tried = Instant::now();
    for (j, &i) in order.iter().enumerate().skip(j0) {
        if let (Some(c), Some(wp)) = (ck, &wpath) {
            let try_now = tried.elapsed() >= c.every.min(Duration::from_secs(2));
            if let Some((body, parts)) = held.take_if(|_| try_now) {
                tried = Instant::now();
                let ok = parts.iter().all(|&p| {
                    super::ckpt::check_part(&super::ckpt::part_path(c.dir, c.name, p)).is_some()
                });
                if ok {
                    super::ckpt::write_atomic(wp, body.as_bytes())?;
                } else {
                    held = Some((body, parts));
                }
            }
            if held.is_none() && last.elapsed() >= c.every {
                last = Instant::now();
                if let Some(ws) = walk.save() {
                    let s = Save {
                        id: w.id.clone(),
                        k,
                        n,
                        j,
                        walk: ws,
                        bufs: bufs.iter().map(|(a, b)| (*a, own(b))).collect(),
                    };
                    let body = serde_json::to_string(&s).map_err(|e| e.to_string())?;
                    held = Some((body, std::mem::take(&mut since)));
                }
            }
        }
        let p = &pts[i];
        let part = i / k;
        let book = p.at.timestamp_nanos_opt().map(|ns| walk.at(p.cex(), ns));
        if !needed[part] {
            continue;
        }
        let b = bufs.entry(part).or_default();
        b.push((i, book));
        if b.len() == k.min(n - part * k) {
            let got = bufs.remove(&part).unwrap_or_default();
            let ms = got
                .into_iter()
                .map(|(i, b)| moment(w, &pts[i], b))
                .collect();
            emit(part, ms);
            since.push(part);
        }
    }
    Ok(n)
}

/// Стаканы точек части — в сохраняемый вид. Ошибок нет.
fn own(b: &[(usize, Shared)]) -> Vec<(usize, Book)> {
    b.iter()
        .map(|(i, x)| (*i, x.clone().map(|r| r.map(|a| (*a).clone()))))
        .collect()
}

/// Снимок годится: у каждой нужной части начатые до снимка точки все сохранены. Ошибок нет.
fn fits(s: &Save, order: &[usize], k: usize, needed: &[bool]) -> bool {
    let mut passed: BTreeMap<usize, usize> = BTreeMap::new();
    for &i in order.iter().take(s.j) {
        *passed.entry(i / k).or_default() += 1;
    }
    let have: BTreeMap<usize, usize> = s.bufs.iter().map(|(p, b)| (*p, b.len())).collect();
    passed
        .iter()
        .all(|(p, c)| !needed.get(*p).copied().unwrap_or(false) || have.get(p) == Some(c))
}

/// Момент точки. Ошибок нет.
fn moment(w: &WindowInfo, p: &Pt, book: Shared) -> Moment {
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
    Moment {
        id: format!("win:{}:{:08}", w.id, p.row),
        t: p.at,
        dir: Direction {
            asset: w.asset.clone(),
            buy_on: p.buy_on.clone(),
            sell_on: p.sell_on.clone(),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        },
        feed,
    }
}
