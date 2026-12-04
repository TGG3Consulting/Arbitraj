//! Файл: replay/run.rs
//! Что делает: этап 7, режим run — прогон по КОПИИ папки данных бота: <data>/arb.sqlite и <data>/ledger.sqlite (только
//! чтение, db.rs), <data>/episodes/*.jsonl.zst (moments.rs), <data>/windows/*.jsonl.zst (feed_window.rs). Каждый
//! момент — строка (eval.rs); фильтры по сети и виду направления; строки — по id. Временная база настроек на момент —
//! в папке tmp (удаляется в конце).
//! Кто вызывает: src/bin/cycle_replay.rs, тесты (tests/cycle_replay.rs).
//! От чего зависит: replay/{db,eval,feed_window,moments,row,settings_at}.rs, core/window_at.rs (Decode).
//! Настройки: на момент — settings_at.rs.

use std::path::PathBuf;

use crate::core::window_at::Decode;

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
}

/// Итог прогона: строки по id и что не прочиталось в базах.
pub struct Out {
    pub rows: Vec<Row>,
    pub skipped: Vec<String>,
}

/// Что делает: прогон (см. шапку). Принимает: параметры, разбор кадров бирж окна. Возвращает: Out.
/// Ошибки: текст — нет файла базы или таблицы, SQLite, временная база.
pub async fn run(o: &Opts, decode: Decode<'_>) -> Result<Out, String> {
    let arb = super::db::open_ro(&o.data.join("arb.sqlite"), "episodes")?;
    let ledger = super::db::open_ro(&o.data.join("ledger.sqlite"), "core_state")?;
    let data = super::db::load(&arb, &ledger)?;
    let mut sa = super::settings_at::SettingsAt::new(
        data.settings.clone(),
        data.history.clone(),
        o.tmp.clone(),
    )?;
    let keep = |r: &Row| {
        o.net.as_ref().is_none_or(|n| &r.net == n) && o.dir.as_ref().is_none_or(|d| &r.dir == d)
    };
    let mut rows = vec![];
    let ep_dir = o.data.join("episodes");
    for e in &data.episodes {
        for m in super::moments::of_episode(&ep_dir, e) {
            let r = super::eval::one(&m, &data.calcs, &mut sa).await;
            if keep(&r) {
                rows.push(r);
            }
        }
    }
    let win_dir = o.data.join("windows");
    for w in &data.windows {
        for m in super::feed_window::of_window(&win_dir, w, decode) {
            let r = super::eval::one(&m, &data.calcs, &mut sa).await;
            if keep(&r) {
                rows.push(r);
            }
        }
    }
    sa.close();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Out {
        rows,
        skipped: data.skipped,
    })
}
