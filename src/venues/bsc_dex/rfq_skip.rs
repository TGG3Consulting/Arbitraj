//! Файл: venues/bsc_dex/rfq_skip.rs
//! Что делает: причина, по которой источник RFQ / книги (Gladius, Fermi, Epsilon, AirSwap, Dexalot, 0x, Hashflow,
//! Native RFQ, Raindex, PancakeSwap X, Ryze, Textile, Clipper) не дал котировку или выпал из сравнения с пулами.
//! Раньше такие отказы молча возвращали котировку пулов — человек не видел, почему источник не участвует.
//! Причина уходит ядру событием MarketEvent::Notice с кодом `dex.rfq_skipped` (журнал и Telegram по экрану
//! «Уведомления»).
//! Решение 512 (Тигран, 07.12.2026): одна и та же причина одного источника на одной площадке шлётся первый раз и
//! повторно — только если изменились настройки ЭТОГО источника (ключи «<папка источника>.*», например pancakex.*,
//! в общей области, в области этой площадки и в остальных областях кроме чужих площадок). Новая причина — новое
//! событие сразу. Смена любой другой настройки (раньше — любое новое поколение настроек) повтора не даёт:
//! 07.12 ~40 правок дали ~40 одинаковых «PancakeSwap X: настройки не приняты».
//! Источник настроек определяется по папке вызывающего файла (venues/bsc_dex/<папка>/…; папка = префикс ключей —
//! gladius, fermi, epsilon, airswap, dexalot, zeroex, hashflow, native_rfq, raindex, pancakex, ryze). Вызов не из
//! папки источника — прежнее правило поколения настроек.
//! Кто вызывает: routing / profile / feed файлы источников RFQ в venues/bsc_dex/*.
//! От чего зависит: parts.rs (Parts: ctx, stats), gateway/events.rs (Notice), settings (Store::all, generation).
//! Настройки: нет (событие включается на экране «Уведомления», notify.event.enabled).

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::panic::Location;
use std::sync::{Mutex, OnceLock};

use super::ctx::Ctx;
use super::parts::Parts;
use super::send::stats::Stats;
use crate::gateway::events::MarketEvent;
use crate::settings::value::Scope;

/// Код события уведомлений «источник RFQ не участвует» (notify/catalog.rs).
pub const CODE: &str = "dex.rfq_skipped";

/// Память: отправленные причины {площадка|источник|текст → отпечаток настроек источника при отправке} и кэш
/// отпечатков {площадка|префикс → (поколение, отпечаток)}, чтобы не перебирать все настройки на каждом тике.
#[derive(Default)]
struct Memory {
    sent: HashMap<String, u64>,
    prints: HashMap<String, (u64, u64)>,
}

static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();

/// Что делает: префикс ключей настроек источника по пути вызывающего файла. Принимает: путь файла
/// («src/venues/bsc_dex/pancakex/market.rs»). Возвращает: «pancakex.»; None — файл не в папке источника. Ошибок нет.
fn prefix(file: &str) -> Option<String> {
    let mut parts = file.split(['/', '\\']);
    parts.find(|p| *p == "bsc_dex")?;
    let dir = parts.next()?;
    parts.next()?;
    (!dir.is_empty()).then(|| format!("{dir}."))
}

/// Что делает: отпечаток значений настроек с префиксом (кроме областей чужих площадок). Принимает: все значения,
/// префикс, id площадки. Возвращает: хеш (порядок значений не важен). Ошибок нет.
fn print(all: &[(String, Scope, serde_json::Value)], prefix: &str, place: &str) -> u64 {
    let mut rows: Vec<String> = all
        .iter()
        .filter(|(n, s, _)| n.starts_with(prefix) && !matches!(s, Scope::Venue(v) if v != place))
        .map(|(n, s, v)| format!("{n}|{}|{v}", s.to_key()))
        .collect();
    rows.sort();
    let mut h = DefaultHasher::new();
    rows.hash(&mut h);
    h.finish()
}

/// Что делает: решает, слать ли причину, и запоминает отправку. Принимает: ключ причины, отпечаток настроек
/// источника. Возвращает: true — причина ещё не отправлялась или настройки источника с тех пор изменились.
/// Ошибок нет (отравленный замок — причина шлётся).
fn due(m: &mut Memory, key: String, fp: u64) -> bool {
    m.sent.insert(key, fp) != Some(fp)
}

/// Что делает: шлёт причину отказа источника (первый раз и после смены настроек этого источника).
/// Принимает: окружение, имя источника, причину (без меняющихся сумм — иначе каждый тик была бы «новая» причина).
/// Возвращает: ничего. Ошибок нет; нет канала событий — ничего (Stats::emit).
#[track_caller]
pub fn note(p: &Parts, source: &str, reason: &str) {
    note_at(&p.ctx, &p.stats, source, reason)
}

/// Что делает: то же, что note, когда под рукой только Ctx и Stats (ленты, профили). Принимает: Ctx, Stats,
/// источник, причину. Возвращает: ничего. Ошибок нет.
#[track_caller]
pub fn note_at(ctx: &Ctx, stats: &Stats, source: &str, reason: &str) {
    let place = ctx.place.id;
    let generation = ctx.settings.generation();
    let pre = prefix(Location::caller().file());
    let send = match MEMORY.get_or_init(Default::default).lock() {
        Err(_) => true,
        Ok(mut m) => {
            let fp = match &pre {
                None => generation,
                Some(pre) => {
                    let slot = format!("{place}|{pre}");
                    match m.prints.get(&slot) {
                        Some((g, fp)) if *g == generation => *fp,
                        _ => {
                            let fp = print(&ctx.settings.all(), pre, place);
                            m.prints.insert(slot, (generation, fp));
                            fp
                        }
                    }
                }
            };
            due(&mut m, format!("{place}|{source}|{reason}"), fp)
        }
    };
    if send {
        stats.emit(MarketEvent::Notice {
            venue: ctx.venue(),
            code: CODE.into(),
            text: format!("{source}: {reason}"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Memory, Scope, due, prefix, print};
    use serde_json::json;

    #[test]
    fn repeat_only_when_source_settings_change() {
        let mut m = Memory::default();
        assert!(due(&mut m, "a|s|x".into(), 1));
        assert!(!due(&mut m, "a|s|x".into(), 1));
        assert!(due(&mut m, "a|s|y".into(), 1));
        assert!(due(&mut m, "a|s|x".into(), 2));
        assert!(!due(&mut m, "a|s|x".into(), 2));
    }

    #[test]
    fn prefix_from_source_folder() {
        assert_eq!(
            prefix("src/venues/bsc_dex/pancakex/market.rs").as_deref(),
            Some("pancakex.")
        );
        assert_eq!(
            prefix("src/venues/bsc_dex/native_rfq/routing.rs").as_deref(),
            Some("native_rfq.")
        );
        assert_eq!(prefix("src/venues/bsc_dex/rfq_skip.rs"), None);
        assert_eq!(prefix("src/notify/heads.rs"), None);
    }

    #[test]
    fn print_ignores_other_sources_and_other_places() {
        let own = |v: i64| ("pancakex.quote_budget_ms".to_string(), Scope::Venue("base_dex".into()), json!(v));
        let base = vec![own(300)];
        let p0 = print(&base, "pancakex.", "base_dex");
        let mut other = base.clone();
        other.push(("dex.gas_limit".into(), Scope::Global, json!(1)));
        other.push(("pancakex.quote_budget_ms".into(), Scope::Venue("eth_dex".into()), json!(9)));
        assert_eq!(print(&other, "pancakex.", "base_dex"), p0);
        assert_ne!(print(&[own(301)], "pancakex.", "base_dex"), p0);
    }
}
