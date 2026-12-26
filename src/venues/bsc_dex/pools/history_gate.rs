//! Файл: venues/bsc_dex/pools/history_gate.rs
//! Что делает: пауза чтения истории пулов V4 из интерфейса (dex.history_scan): выключено — чтение останавливается
//! перед следующим куском (место сохранено в SQLite, уже найденные пулы слушаются, виды пулов не выключаются) и ждёт
//! включения без опроса — по событию изменения настройки. Так на бесплатном тарифе узла экономятся CU (eth_getLogs).
//! Не задана — чтение не идёт (как выключено), с записью в журнал.
//!
//! Кто вызывает: pools/history_v4.rs (перед каждым куском), pools/history_start.rs (from_block).
//! От чего зависит: ctx.rs, settings/live.rs (Watch), settings/store.rs (subscribe).
//! Решение 687, дополнение: dex.history_from_block [DEX] — своё разрешение одной DEX: задан начальный блок — её история читается
//! от него и при выключенной dex.history_scan (у остальных DEX площадки ничего не меняется).
//! Настройки: dex.history_scan [bsc_dex], dex.history_from_block [DEX].

use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Настройка начального блока истории одной DEX.
pub const FROM: &str = "dex.history_from_block";

/// Начальный блок истории DEX `id` (dex.history_from_block). None — не задан. Ошибок нет.
pub fn from_block(ctx: &Ctx, id: &str) -> Option<u64> {
    ctx.dex_int(FROM, id).ok()
}

/// Ждёт, пока чтение истории разрешено. Принимает: id DEX (свой начальный блок — разрешение), подпись вида пула для журнала. Возвращает сразу, если разрешено;
/// иначе — одна запись «на паузе» и ожидание включения. false — поток изменений настроек закрыт. Ошибок нет.
pub async fn allowed(ctx: &Ctx, id: &str, what: &str) -> bool {
    let mut w = ctx.watch(vec!["dex.history_scan".into(), FROM.into()]);
    let mut told = false;
    loop {
        let own = from_block(ctx, id).is_some();
        match ctx.flag("dex.history_scan") {
            res if own || matches!(res, Ok(true)) => {
                if told {
                    let msg = format!("{what}: чтение истории продолжено (dex.history_scan или dex.history_from_block)");
                    ctx.log(Level::Info, "dex.scan", msg, None).await;
                }
                return true;
            }
            Ok(false) | Err(_) if told => {}
            res => {
                told = true;
                let why = match res {
                    Err(e) => e.message,
                    _ => "выключено (dex.history_scan; только для этой DEX — dex.history_from_block)".into(),
                };
                let msg = format!("{what}: чтение истории на паузе — {why}");
                ctx.log(Level::Info, "dex.scan", msg, None).await;
            }
        }
        if w.next().await.is_none() {
            return false;
        }
    }
}
