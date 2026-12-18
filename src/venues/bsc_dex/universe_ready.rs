//! Файл: venues/bsc_dex/universe_ready.rs
//! Что делает: решение 564, суд С-7-1 (Б1 review-7) — «вселенная готова считать»: путь циклов по вселенной включается
//! (universe_link::live) только когда проход по ней может дать сигналы — заданы dex_dex.enum_max_branches и
//! dex_dex.enum_max_ms (пределы перебора, quote/cycle_scan_uni.rs), money.max_per_trade_usd (верх входа сигнала) и есть
//! якорь USD-монеты сети (Tokens::usdt вселенной — quote/usd_anchor.rs); путь через фоновый граф — ещё и снимок графа
//! вселенной опубликован и собран на текущем якоре (суд С-7-2, Б3: владелец «запущен» до первого снимка — graph_owner.rs
//! ensure; без снимка проход падает на StaleData, cycle_scan_uni.rs:70). Не готова — прежний путь по рынку (как без службы
//! вселенной), чтобы сигналы DEX ↔ DEX живого BSC не пропадали ни на одном шаге выкладки (служба вселенной уже идёт, а
//! enum_* ещё не заданы). Переход «готова / не готова» — одна запись в журнал dex.universe на площадку (первое решение
//! после запуска процесса — тоже запись); повтор того же состояния — без записи.
//! Кто вызывает: universe_link.rs (live).
//! От чего зависит: ctx.rs (чтение настроек, журнал), parts_universe.rs (Universe.tokens, reg), tokens.rs (usdt,
//! decimals_known), pools/{graph_read (active), graph_snap (снимок и его basis)}.rs,
//! pools/universe.rs (KIND журнала).
//! Настройки: dex_dex.enum_max_branches, dex_dex.enum_max_ms, money.max_per_trade_usd, venue.quote_asset /
//! dex.settlement_contract (якорь — через Tokens::usdt).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::parts_universe::Universe;

/// Последнее решение по площадке: готова ли вселенная считать.
static LAST: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);

/// Что делает: почему вселенная не готова считать (см. шапку). Принимает: окружение площадки, вселенную.
/// Возвращает: None — готова; Some(причина). Ошибок нет.
pub fn why_not(ctx: &Ctx, u: &Universe) -> Option<String> {
    for k in ["dex_dex.enum_max_branches", "dex_dex.enum_max_ms"] {
        if ctx.int(k).is_err() {
            return Some(format!("не задана {k} (пределы перебора кругов)"));
        }
    }
    if ctx.dec("money.max_per_trade_usd").is_err() {
        return Some("не задана money.max_per_trade_usd (верх входа сигнала цикла)".into());
    }
    let anchor = match u.tokens.usdt(ctx) {
        Ok(a) => a,
        Err(e) => return Some(format!("не задан якорь USD-монеты сети: {}", e.message)),
    };
    // Суд С-7-2 (Б3): путь через фоновый граф — только когда его снимок опубликован и собран на текущем якоре (иначе
    // проход вселенной падает на StaleData — graph_read::current, а прежний путь не идёт: сигналов не было бы на время
    // первой сборки и после смены якоря). Свой сеанс без фонового графа строит граф в проходе — условия нет.
    if super::pools::graph_read::active(ctx, &u.reg) {
        let Some(s) = u.reg.graph_cache().bg().load() else {
            return Some("снимка фонового графа вселенной ещё нет (первая сборка)".into());
        };
        let dec_differs = u.tokens.decimals_known(anchor).is_some_and(|d| d != s.basis.usdt_dec);
        if s.basis.usdt != anchor || dec_differs {
            return Some("снимок фонового графа вселенной собран на другом якоре — ждёт пересборки".into());
        }
    }
    None
}

/// Что делает: запомнить решение площадки. Принимает: id площадки, готова ли. Возвращает: true — это переход (или первое
/// решение), нужна запись в журнал. Ошибок нет.
pub fn changed(venue: &str, ok: bool) -> bool {
    LAST.lock().unwrap_or_else(|p| p.into_inner()).insert(venue.to_string(), ok) != Some(ok)
}

/// Что делает: готова ли вселенная считать; на переходе — запись в журнал dex.universe (фоновой задачей, вне рантайма
/// tokio — без записи). Принимает: окружение площадки, вселенную. Возвращает: готова ли. Ошибок нет.
pub fn ready(ctx: &Ctx, u: &Universe) -> bool {
    let why = why_not(ctx, u);
    let ok = why.is_none();
    if changed(ctx.place.id, ok)
        && let Ok(rt) = tokio::runtime::Handle::try_current()
    {
        let ctx = ctx.clone();
        let msg = match why {
            None => "вселенная готова считать — циклы DEX ↔ DEX по вселенной пулов".to_string(),
            Some(w) => format!("вселенная не готова считать ({w}) — циклы DEX ↔ DEX прежним путём по рынку"),
        };
        let level = if ok { Level::Info } else { Level::Warn };
        rt.spawn(async move { ctx.log(level, super::pools::universe::KIND, msg, None).await });
    }
    ok
}
