//! Файл: venues/bsc_dex/universe_ready.rs
//! Что делает: решение 564, суд С-7-1 (Б1 review-7) — «вселенная готова считать»: путь циклов по вселенной включается
//! (universe_link::live) только когда проход по ней может дать сигналы — заданы dex_dex.enum_max_branches и
//! dex_dex.enum_max_ms (пределы перебора, quote/cycle_scan_uni.rs), money.max_per_trade_usd (верх входа сигнала) и
//! есть якорь USD-монеты сети (Tokens::usdt вселенной — quote/usd_anchor.rs), балансы баз хоть одного проверяемого
//! кошелька «DEX ↔ DEX» прочитаны (суд С-8-2, quote/cycle_held.rs); путь через фоновый граф — ещё и снимок
//! графа вселенной годен для прохода — то же условие, что у прохода (graph_read::usable — current без побочных
//! действий): опубликован, на текущем якоре, не отстал больше dex.graph_max_lag_ms (суды С-7-2 Б3, С-7-3 П2, П3:
//! владелец «запущен» до первого снимка — graph_owner.rs ensure; без годного снимка проход падает на StaleData,
//! cycle_scan_uni.rs:70). Не готова — прежний путь по рынку (как без службы вселенной), чтобы сигналы DEX ↔ DEX
//! живого BSC не пропадали ни на одном шаге выкладки (служба вселенной уже идёт, а enum_* ещё не заданы). Переход
//! «готова / не готова» — одна запись в журнал dex.universe на площадку (первое решение после запуска процесса — тоже
//! запись); повтор того же состояния — без записи. Суд С-8-4 (Г1): первым — служба вселенной работает (Universe.running,
//! universe_session.rs); остановлена на ходу или сеанс ждёт рынок — прежний путь.
//! Кто вызывает: universe_link.rs (live).
//! От чего зависит: ctx.rs (чтение настроек, журнал), parts_universe.rs (Universe.tokens, reg), tokens.rs (usdt,
//! decimals_known), pools/{graph_read (active, usable), graph_snap (basis снимка)}.rs,
//! pools/universe.rs (KIND журнала).
//! Настройки: dex_dex.enum_max_branches, dex_dex.enum_max_ms, dex_dex.max_cycles_memory (суд С-8-5), money.max_per_trade_usd, venue.quote_asset /
//! dex.settlement_contract (якорь — через Tokens::usdt), dex.graph_background, dex.graph_max_lag_ms (через graph_read).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::parts_universe::Universe;

/// Последнее решение по площадке: готова ли вселенная считать.
static LAST: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);
/// Суд С-8-5 (П2-2): последнее решение проверки балансов баз по площадке — причина «не готова» (готова — записи нет).
static WHY: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

/// Что делает: почему вселенная не готова считать (см. шапку). Принимает: окружение площадки, вселенную.
/// Возвращает: None — готова; Some(причина). Ошибок нет.
pub fn why_not(ctx: &Ctx, u: &Universe) -> Option<String> {
    // Суд С-8-4 (Г1): служба вселенной остановлена на ходу (или сеанс ждёт рынок) — прежний путь: снимок и свои пулы
    // вселенной больше не обновляются её сеансом.
    if !u.running.load(std::sync::atomic::Ordering::Acquire) {
        return Some("служба вселенной не работает (остановлена или ждёт рынок) — прежний путь".into());
    }
    for k in ["dex_dex.enum_max_branches", "dex_dex.enum_max_ms"] {
        if ctx.int(k).is_err() {
            return Some(format!("не задана {k} (пределы перебора кругов)"));
        }
    }
    if super::quote::cycle_bases_gate::cap_usd(ctx).is_err() {
        return Some("не задана money.max_per_trade_usd (верх входа сигнала цикла)".into());
    }
    // Решение 638: якорь — закреплённый, один на всю проверку, как у котировки прохода (universe_link.rs quoting_of).
    let tokens = u.tokens.pin_anchor(ctx);
    let anchor = match tokens.usdt(ctx) {
        Ok(a) => a,
        Err(e) => return Some(format!("не задан якорь USD-монеты сети: {}", e.message)),
    };
    // Суды С-7-2 (Б3), С-7-3 (П2): путь через фоновый граф — только когда проход сможет взять его снимок: то же
    // условие, что у прохода (graph_read::usable — та же проверка, что current, без побочных действий: снимок
    // опубликован, собран на текущем якоре и его decimals, не отстал больше dex.graph_max_lag_ms). Иначе проход падал
    // бы на StaleData (cycle_uni_graph.rs prepare), а прежний путь не шёл: сигналов не было бы на время первой
    // сборки, после смены якоря и при отставании снимка. decimals якоря — известные токенам вселенной; не известны —
    // из basis снимка (сверяется адрес; полная сверка decimals — в проходе). Свой сеанс без фонового графа строит
    // граф в проходе — условия нет.
    // Суд С-8-5 (П2-5): память лучших кругов на базу — dex_dex.max_cycles_memory ≥ dex_dex.max_cycles.
    if let Ok((_, cap)) = super::quote::cycle_scan::limits(ctx)
        && let Err(e) = super::quote::cycle_wait::memory_cap(ctx, cap)
    {
        return Some(e.message);
    }
    // Суд С-8-2: балансы баз ни одного кошелька «DEX ↔ DEX» не прочитаны (последнее чтение прохода, cycle_held.rs) —
    // база режима кошелька не сверяется: не готова, прежний путь. Суд С-8-5 (П2-2): замок памяти занят проходом —
    // решение этой проверки прежнее (последнее, записанное при свободном замке, с его причиной).
    let held = match u.scan.try_lock() {
        Ok(m) => {
            let w = super::quote::cycle_held::why(&m);
            let mut last = WHY.lock().unwrap_or_else(|p| p.into_inner());
            match &w {
                Some(x) => last.insert(ctx.place.id.to_string(), x.clone()),
                None => last.remove(ctx.place.id),
            };
            w
        }
        Err(_) => WHY.lock().unwrap_or_else(|p| p.into_inner()).get(ctx.place.id).cloned(),
    };
    if held.is_some() {
        return held;
    }
    if super::pools::graph_read::active(ctx, &u.reg) {
        let bg = u.reg.graph_cache().bg();
        let dec = tokens.decimals_known(anchor).or_else(|| bg.load().map(|s| s.basis.usdt_dec)).unwrap_or(0);
        // Суд С-7-3 (П3): только чтение (usable) — счётчики и тревоги фонового графа пишет только расчёт (current).
        match super::pools::graph_read::usable(ctx, &u.reg, &tokens, dec) {
            Ok(l) => {
                if let Some(why) = l.reason() {
                    return Some(format!("граф вселенной: {why}"));
                }
            }
            Err(e) => return Some(format!("граф вселенной: {}", e.message)),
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
            Some(w) if u.alone => {
                format!("вселенная не готова считать ({}) — кругов DEX ↔ DEX пока нет", w.replace(" — прежний путь", ""))
            }
            Some(w) => format!("вселенная не готова считать ({w}) — циклы DEX ↔ DEX прежним путём по рынку"),
        };
        let level = if ok { Level::Info } else { Level::Warn };
        rt.spawn(async move { ctx.log(level, super::pools::universe::KIND, msg, None).await });
    }
    ok
}
