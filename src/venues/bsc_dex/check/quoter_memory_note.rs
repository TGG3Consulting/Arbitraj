//! Файл: venues/bsc_dex/check/quoter_memory_note.rs
//! Что делает: решение 261 — сравнение памяти пула с сетью на голове H сверки (вынесено чистым переносом из
//! check/quoter_one.rs — файл был больше 200 строк; решение 581, Б5) → заметка пула (экран «Монеты» → «Глубина») и
//! запись в журнал dex.quoter_memory при смене (появилась, сменился вид причины, ушла), без паузы и без алерта.
//! Решение 581 (Г1): у видов «каждым блоком» (check/memory_proof_rules.rs each_block, time_driven: Bancor 2.1,
//! Mooniswap, Solidly, Curve, TopazCl, Temple и др.) состояние памяти с сетью НЕ сравнивается — оно законно меняется
//! без событий пула; вместо этого — «чтение каждым блоком отстаёт», если H − synced_block (блок последнего чтения пула,
//! pools/load.rs) больше dex.quoter_memory_lag_blocks; полное перечитывание (check/quoter_memory_fix.rs on_lag) для них
//! не зовётся. Итог — Note {Состояние, Чтение}. Решение 581 (Г2): в данных записи — source (market | universe).
//! Кто вызывает: check/quoter_one.rs.
//! От чего зависит: check/quoter_block.rs (Head, memory_lag, MEMORY_LAG), check/memory_proof_rules.rs,
//! check/quoter_memory_fix.rs, check/quoter_sides.rs, pools/progress.rs (reason_key).
//! Настройки: dex.quoter_memory_lag_blocks [bsc_dex] (необязательна: не задана — сравнения нет).

use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::pools::listen::Pools;
use super::super::pools::progress::reason_key;
use super::super::pools::registry::Entry;
use super::memory_proof_rules::{each_block, time_driven};
use super::quoter_block::{self, Head, MEMORY_LAG};
use super::quoter_sides::QuoterSides;

/// Что не сошлось у памяти пула с сетью на H (решение 581, Г1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// Событийный вид: состояние памяти не равно состоянию на H (решение 261) — доказательство и перечитывание (382).
    State(String),
    /// Вид «каждым блоком»: последнее чтение пула отстаёт от головы больше допуска.
    Reading(String),
}

impl Note {
    /// Текст заметки. Ошибок нет.
    pub fn text(&self) -> &str {
        match self {
            Note::State(t) | Note::Reading(t) => t,
        }
    }
}

/// Источник записи журнала сверки (решение 581, Г2): «universe» — окружение вселенной DEX ↔ DEX, иначе «market».
/// Ошибок нет.
pub fn source(ctx: &Ctx) -> &'static str {
    if ctx.universe { "universe" } else { "market" }
}

/// Отставание чтения вида «каждым блоком» (чистая). Принимает: запись памяти, голову H, допуск (блоков). Возвращает:
/// причину или None (H − synced_block не больше допуска). Ошибок нет.
pub fn reading_lag(mem: &Entry, head: u64, lag: u64) -> Option<String> {
    (head.saturating_sub(mem.synced_block) > lag).then(|| {
        format!(
            "чтение каждым блоком отстаёт: последнее — блок {}, голова {head}, отставание больше {MEMORY_LAG} = {lag}",
            mem.synced_block
        )
    })
}

/// Память против сети на H (чистая, см. шапку). Принимает: запись памяти, свежую запись на H, H, допуск. Возвращает:
/// заметку или None. Ошибок нет.
pub fn note(mem: &Entry, fresh: &Entry, head: u64, lag: u64) -> Option<Note> {
    if each_block(mem) || time_driven(mem) {
        return reading_lag(mem, head, lag).map(Note::Reading);
    }
    quoter_block::memory_lag(mem, fresh, head, lag).map(Note::State)
}

/// Сравнение памяти с сетью на H → заметка пула и запись в журнал при смене (появилась, сменился вид причины, ушла).
/// Принимает: пулы, запись из памяти, голову, сверку сторон. Ошибок нет.
pub(super) async fn memory(p: &Pools, e: &Entry, h: &Head, now: &mut QuoterSides) {
    // Пул на H не прочитан — сравнивать не с чем, прежняя заметка остаётся. Настройка не задана — сравнение не
    // выполняется, заметки нет (без записи в журнал).
    let Head::Ready { block, entry } = h else {
        return;
    };
    let Ok(lag) = p.ctx.int(MEMORY_LAG) else {
        now.memory = None;
        return;
    };
    let note = note(e, entry, *block, lag);
    // Решение 382: «память отстаёт» — пул на полное чтение, только если ошибка доказана на блоке памяти
    // (check/quoter_memory_fix.rs, ревью Б1). Решение 581 (Г1): отставание чтения «каждым блоком» — не зовётся.
    if matches!(note, Some(Note::State(_))) {
        super::quoter_memory_fix::on_lag(p, e, *block, entry);
    }
    let note = note.map(|n| n.text().to_string());
    let changed = match (&now.memory, &note) {
        (None, None) => false,
        (Some(a), Some(b)) => reason_key(a) != reason_key(b),
        _ => true,
    };
    if changed {
        let (level, text) = match &note {
            Some(n) => (Level::Warn, format!("{} {}: {n}", e.family.title, e.ticker)),
            None => (
                Level::Info,
                format!("{} {}: память снова равна сети", e.family.title, e.ticker),
            ),
        };
        let data = serde_json::json!({
            "pool": e.pool.reference,
            "memory_block": e.synced_block,
            "head_block": block,
            "source": source(&p.ctx),
        });
        p.ctx
            .log(level, "dex.quoter_memory", text, Some(data))
            .await;
    }
    now.memory = note;
}
