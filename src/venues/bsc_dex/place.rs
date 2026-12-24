//! Файл: venues/bsc_dex/place.rs (модуль resubscribe::place)
//! Что делает: решение 579, этап 1 (проект nocex/design.md §1, §5; суды 11:35 О-1 (б), 11:50 Б1, 11:55 Р3-Б1, Р4-Н1) —
//! автомат Площадки DEX. Площадка — голова Parts.heads, канал событий ядра, задачи кошельков, прогрев чаевых и книги RFQ
//! без рыночной подписки (задачи — place_tasks.rs, окружение слушателей — place_pools.rs). Режимы:
//! - НЕТ — Площадки нет (не прикреплена или выключена); ЖДЁТ — прикреплена, у сети есть биржи: ждёт подписку, задач нет,
//!   Parts не трогается (живой BSC до первой остановки рынка — О-1 (б));
//! - П — Площадка работает (рынка нет); Р — рыночная подписка (задачи — прежние строки resubscribe.rs).
//!
//! Переходы (`step`, чистая логика без ввода-вывода — тесты tests/nocex_579_place.rs):
//! - attach: НЕТ/ЖДЁТ → П, если cexless ∧ жива; не жива — НЕТ и отказ ядру (этап 2, Н1 критики реализации этапа 1:
//!   ядро не запоминает «прикреплена» и повторит на пересборке); иначе ЖДЁТ (запись «не запущена» — один раз на
//!   процесс, только когда у сети есть биржи); П тем же каналом — ничего, другим — перезапуск задач; Р — запомнить канал и cexless, attached = да
//!   (DEX выключили и включили при удержанной подписке — Р4-Н1), ничего не запускать;
//! - detach: attached = нет; П → НЕТ (задачи гаснут, «остановлена»); ЖДЁТ → НЕТ; Р — рыночные задачи не трогаются
//!   (подписка может держаться по решению 196, core/feed_hold.rs), следующая остановка — в НЕТ;
//! - список ≠ ∅: П → передача подписке (Ok — Р «передана», Err — П «возвращена», задачи снова, Н2); иначе — прежняя
//!   подписка (Ok — Р; Err — режим прежний);
//! - список = ∅: Р → прежний stop, затем П («после остановки подписки») только при attached ∧ жива, иначе НЕТ (Р3-Б1);
//!   НЕТ/ЖДЁТ — прежний stop без перехода (как до 579); П — ничего (stop снял бы кошельки Площадки).
//!
//! «Жива» = venue.enabled своей площадки, читается в момент перехода (для DEX это net_off::live ядра).
//! Владелец: всё — под Subs.change (resubscribe.rs); зеркало режима — AtomicU8 для чтения без замка (Р3-Н3, этап 2).
//! Кто вызывает: resubscribe.rs (subscribe), venue.rs (attach_place, detach_place) — через place_tasks.rs.
//! От чего зависит: resubscribe.rs (Subs, Started), place_state.rs (Place, Run), place_tasks.rs, place_pools.rs.
//! Настройки: venue.enabled [площадка DEX] — только чтение; новых нет.

#[path = "place_cash_tokens.rs"]
mod place_cash_tokens;
#[path = "place_pools.rs"]
mod place_pools;
#[path = "place_state.rs"]
mod place_state;
#[path = "place_tasks.rs"]
mod place_tasks;
#[path = "resubscribe_reread.rs"]
mod reread; // решение 622: снять и перечитать пулы под адресом ключа
#[cfg(test)]
#[path = "place_tests.rs"]
mod place_tests;

pub use place_state::{Mirror, Place};

/// Режим Площадки (значение зеркала AtomicU8).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    No = 0,
    Wait = 1,
    P = 2,
    R = 3,
}

/// Событие автомата. `live` — venue.enabled своей площадки в момент события.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ev {
    /// Ядро прикрепило Площадку; `same_out` — тот же канал, что запомнен.
    Attach {
        cexless: bool,
        live: bool,
        same_out: bool,
    },
    Detach,
    /// Подписка с непустым списком монет.
    List,
    /// Подписка с пустым списком (остановка рынка).
    Empty {
        live: bool,
    },
}

/// Что сделать адаптеру по событию (place_tasks.rs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Отказ attach: площадка не жива (Н1) — ядру ошибка, «прикреплена» не запоминается.
    Refuse,
    /// Запустить задачи Площадки (с кошельками).
    Start,
    /// Перезапустить задачи Площадки с новым каналом.
    Restart,
    /// Погасить задачи Площадки (и кошельки).
    Stop,
    /// Передача подписке: погасить задачи П (кроме кошельков), прежний subscribe_locked; итог — `handed`.
    Handover,
    /// Прежний subscribe_locked; итог — `subscribed`.
    Market,
    /// Прежний stop; `then_p` — затем запустить Площадку.
    StopMarket {
        then_p: bool,
    },
}

/// Запись журнала venue.heads о переходе (И4: переход — одна запись).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    StartedNoCex,
    StartedAfterStop,
    Handed,
    Returned,
    Stopped,
    NotStarted,
}

/// Состояние автомата (без задач и канала).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub mode: Mode,
    pub attached: bool,
    pub cexless: bool,
    /// Запись «не запущена» уже была (один раз на процесс).
    pub told_wait: bool,
}

/// Что делает: шаг автомата (см. шапку). Принимает: состояние (меняется), событие. Возвращает: действие и запись.
/// Ошибок нет.
pub fn step(s: &mut State, ev: Ev) -> (Act, Option<Note>) {
    use Mode::*;
    let (mode, act, note) = match (s.mode, ev) {
        (
            m,
            Ev::Attach {
                cexless,
                live,
                same_out,
            },
        ) => {
            s.attached = true;
            s.cexless = cexless;
            match m {
                No | Wait if !live => {
                    s.attached = false;
                    (No, Act::Refuse, None)
                }
                No | Wait if cexless => (P, Act::Start, Some(Note::StartedNoCex)),
                No | Wait => {
                    // «у сети есть биржи» — площадка жива (не жива — Refuse выше; Н10 критики реализации).
                    let tell = !cexless && !s.told_wait;
                    s.told_wait |= tell;
                    (Wait, Act::Nothing, tell.then_some(Note::NotStarted))
                }
                P if same_out => (P, Act::Nothing, None),
                P => (P, Act::Restart, None),
                R => (R, Act::Nothing, None),
            }
        }
        (m, Ev::Detach) => {
            s.attached = false;
            match m {
                P => (No, Act::Stop, Some(Note::Stopped)),
                Wait | No => (No, Act::Nothing, None),
                R => (R, Act::Nothing, None),
            }
        }
        (P, Ev::List) => (P, Act::Handover, None),
        (m, Ev::List) => (m, Act::Market, None),
        (R, Ev::Empty { live }) if s.attached && live => (
            P,
            Act::StopMarket { then_p: true },
            Some(Note::StartedAfterStop),
        ),
        (R, Ev::Empty { .. }) => (No, Act::StopMarket { then_p: false }, None),
        (m @ (No | Wait), Ev::Empty { .. }) => (m, Act::StopMarket { then_p: false }, None),
        (P, Ev::Empty { .. }) => (P, Act::Nothing, None),
    };
    s.mode = mode;
    (act, note)
}

/// Что делает: итог передачи П → Р. Принимает: состояние, удалась ли подписка. Возвращает: запись. Ошибок нет.
pub fn handed(s: &mut State, ok: bool) -> Note {
    s.mode = if ok { Mode::R } else { Mode::P };
    if ok { Note::Handed } else { Note::Returned }
}

/// Что делает: итог прежней подписки из НЕТ/ЖДЁТ/Р: Ok — Р, Err — режим прежний. Ошибок нет.
pub fn subscribed(s: &mut State, ok: bool) {
    if ok {
        s.mode = Mode::R;
    }
}

/// Что делает: «жива» — venue.enabled своей площадки сейчас (не задана — нет). Ошибок нет.
fn alive(p: &crate::venues::bsc_dex::parts::Parts) -> bool {
    p.ctx.flag("venue.enabled").unwrap_or(false)
}

/// Что делает: текст записи журнала venue.heads (проект §2). Принимает: запись. Ошибок нет.
pub fn text(n: Note) -> &'static str {
    match n {
        Note::StartedNoCex => "Площадка: запущена (бирж сети нет)",
        Note::StartedAfterStop => "Площадка: запущена (после остановки подписки)",
        Note::Handed => "Площадка: передана подписке",
        Note::Returned => "Площадка: возвращена (подписка на рынок не удалась)",
        Note::Stopped => "Площадка: остановлена",
        Note::NotStarted => "Площадка не запущена: у сети есть биржи — ждёт подписку",
    }
}
