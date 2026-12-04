//! Файл: replay/run.rs
//! Что делает: этап 7, режим run — прогон по КОПИИ папки данных бота: <data>/arb.sqlite и <data>/ledger.sqlite (только
//! чтение, db.rs), <data>/episodes/*.jsonl.zst (moments.rs), <data>/windows/*.jsonl.zst (feed_window.rs). Каждый
//! момент — строка (eval.rs); фильтры по сети и виду направления; строки — по id. Временная база настроек на момент —
//! в папке tmp (у каждого потока своя подпапка; удаляется в конце).
//! Параллельность: эпизоды и окна независимы — их разбирают `threads` потоков ОС (у каждого свой однопоточный tokio и
//! свой SettingsAt). Строки собираются по номеру эпизода/окна в том же порядке, что при одном потоке, затем та же
//! устойчивая сортировка по id — файл байт в байт один и тот же при любом числе потоков.
//! Прогресс — в stderr раз в 30 с (progress.rs): эпизодов/окон обработано из всего, строк, прошедшее время, без сумм.
//! Кто вызывает: src/bin/cycle_replay.rs, тесты (tests/cycle_replay.rs).
//! От чего зависит: replay/{db,eval,feed_window,moments,row,settings_at,progress}.rs, core/window_at.rs (Decode).
//! Настройки: на момент — settings_at.rs.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::window_at::Decode;

use super::progress::Progress;
use super::row::Row;

/// Параметры прогона.
pub struct Opts {
    /// Копия папки данных бота.
    pub data: PathBuf,
    /// Сеть (bsc, base …); None — все.
    pub net: Option<String>,
    /// Вид направления (cex_dex, dex_cex, cex_cex); None — все.
    pub dir: Option<String>,
    /// Папка временной базы настроек (вне папки данных).
    pub tmp: PathBuf,
    /// Потоков разбора (0 считается как 1).
    pub threads: usize,
}

/// Итог прогона: строки по id и что не прочиталось в базах.
pub struct Out {
    pub rows: Vec<Row>,
    pub skipped: Vec<String>,
}

/// Что делает: прогон (см. шапку). Принимает: параметры, разбор кадров бирж окна. Возвращает: Out.
/// Ошибки: текст — нет файла базы или таблицы, SQLite, временная база, запуск потока.
pub async fn run(o: &Opts, decode: Decode<'_>) -> Result<Out, String> {
    let arb = super::db::open_ro(&o.data.join("arb.sqlite"), "episodes")?;
    let ledger = super::db::open_ro(&o.data.join("ledger.sqlite"), "core_state")?;
    let data = super::db::load(&arb, &ledger)?;
    drop((arb, ledger));
    let n_ep = data.episodes.len();
    let total = n_ep + data.windows.len();
    let n = o.threads.max(1);
    let next = AtomicUsize::new(0);
    let prog = Progress::new(n_ep, data.windows.len());
    let got: Mutex<Vec<(usize, Vec<Row>)>> = Mutex::new(Vec::with_capacity(total));
    let ep_dir = o.data.join("episodes");
    let win_dir = o.data.join("windows");
    let keep = |r: &Row| {
        o.net.as_ref().is_none_or(|n| &r.net == n) && o.dir.as_ref().is_none_or(|d| &r.dir == d)
    };
    // Один поток: разбирает эпизоды/окна по общему счётчику, пока они есть.
    let work = |k: usize| -> Result<(), String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("поток {k}: {e}"))?;
        rt.block_on(async {
            let mut sa = super::settings_at::SettingsAt::new(
                data.settings.clone(),
                data.history.clone(),
                o.tmp.join(format!("t{k}")),
            )?;
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= total {
                    break;
                }
                let ms = if i < n_ep {
                    super::moments::of_episode(&ep_dir, &data.episodes[i])
                } else {
                    super::feed_window::of_window(&win_dir, &data.windows[i - n_ep], decode)
                };
                let mut rows = vec![];
                for m in &ms {
                    let r = super::eval::one(m, &data.calcs, &mut sa).await;
                    if keep(&r) {
                        rows.push(r);
                    }
                }
                prog.done(i < n_ep, rows.len());
                got.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((i, rows));
            }
            sa.close();
            Ok(())
        })
    };
    let work = &work;
    let res: Vec<Result<(), String>> = std::thread::scope(|sc| {
        let _tick = prog.start(sc);
        let hs: Vec<_> = (0..n).map(|k| sc.spawn(move || work(k))).collect();
        hs.into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("поток прогона упал".into()))
            })
            .collect()
    });
    let _ = std::fs::remove_dir_all(&o.tmp);
    res.into_iter().collect::<Result<Vec<()>, String>>()?;
    let mut got = got.into_inner().unwrap_or_else(|e| e.into_inner());
    // Порядок одного потока: эпизоды, потом окна, по номеру; затем устойчивая сортировка по id (как раньше).
    got.sort_by_key(|(i, _)| *i);
    let mut rows: Vec<Row> = got.into_iter().flat_map(|(_, r)| r).collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Out {
        rows,
        skipped: data.skipped,
    })
}
