//! Файл: venues/bsc_dex/rfq_skip.rs
//! Что делает: причина, по которой источник RFQ / книги (Gladius, Fermi, Epsilon, AirSwap, Dexalot, 0x, Hashflow,
//! Native RFQ, Raindex, PancakeSwap X, Ryze, Textile, Clipper) не дал котировку или выпал из сравнения с пулами.
//! Раньше такие отказы молча возвращали котировку пулов — человек не видел, почему источник не участвует.
//! Причина уходит ядру событием MarketEvent::Notice с кодом `dex.rfq_skipped` (журнал и Telegram по экрану
//! «Уведомления»). Одна и та же причина одного источника на одной площадке шлётся один раз на поколение настроек
//! (смена любой настройки — снова видна): без числовых интервалов и без потока повторов на каждый тик.
//! Кто вызывает: routing / profile / feed файлы источников RFQ в venues/bsc_dex/*.
//! От чего зависит: parts.rs (Parts: ctx, stats), gateway/events.rs (Notice).
//! Настройки: нет (событие включается на экране «Уведомления», notify.event.enabled).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use super::ctx::Ctx;
use super::parts::Parts;
use super::send::stats::Stats;
use crate::gateway::events::MarketEvent;

/// Код события уведомлений «источник RFQ не участвует» (notify/catalog.rs).
pub const CODE: &str = "dex.rfq_skipped";

/// Уже отправленные причины текущего поколения настроек: (поколение, {площадка|источник|текст}).
static SEEN: OnceLock<Mutex<(u64, HashSet<String>)>> = OnceLock::new();

/// Что делает: отмечает причину и решает, слать ли её. Принимает: поколение настроек, ключ. Возвращает: true —
/// причина в этом поколении ещё не отправлялась. Ошибок нет (отравленный замок — причина шлётся).
fn first(generation: u64, key: String) -> bool {
    let Ok(mut seen) = SEEN
        .get_or_init(|| Mutex::new((generation, HashSet::new())))
        .lock()
    else {
        return true;
    };
    if seen.0 != generation {
        *seen = (generation, HashSet::new());
    }
    seen.1.insert(key)
}

/// Что делает: шлёт причину отказа источника (один раз на поколение настроек для пары источник + текст).
/// Принимает: окружение, имя источника, причину (без меняющихся сумм — иначе каждый тик была бы «новая» причина).
/// Возвращает: ничего. Ошибок нет; нет канала событий — ничего (Stats::emit).
pub fn note(p: &Parts, source: &str, reason: &str) {
    note_at(&p.ctx, &p.stats, source, reason)
}

/// Что делает: то же, что note, когда под рукой только Ctx и Stats (ленты, профили). Принимает: Ctx, Stats,
/// источник, причину. Возвращает: ничего. Ошибок нет.
pub fn note_at(ctx: &Ctx, stats: &Stats, source: &str, reason: &str) {
    let key = format!("{}|{source}|{reason}", ctx.place.id);
    if first(ctx.settings.generation(), key) {
        stats.emit(MarketEvent::Notice {
            venue: ctx.venue(),
            code: CODE.into(),
            text: format!("{source}: {reason}"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::first;

    #[test]
    fn once_per_generation() {
        assert!(first(7, "a|s|x".into()));
        assert!(!first(7, "a|s|x".into()));
        assert!(first(7, "a|s|y".into()));
        assert!(first(8, "a|s|x".into()));
    }
}
