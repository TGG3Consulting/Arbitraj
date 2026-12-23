//! Файл: tests/nocex_579_step_races.rs
//! Что делает: решение 579, этап 1 (проект рев.6, заметки судьи — nocex/design.md §1, §7) — чистая логика автомата
//! Площадки DEX: Г5 (подписка удержана, решение 196), Т1г (Р4-Н1), Г6/Г7 (передача и возврат), ЖДЁТ —attach(cexless)→ П,
//! запись «не запущена» — только у живой площадки с биржами (Н10 критики реализации).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::resubscribe::place.

use arb::venues::bsc_dex::resubscribe::place::{
    Act, Ev, Mode, Note, State, handed, step, subscribed,
};

/// Шаг attach. Ошибок нет.
fn attach(cexless: bool, live: bool, same_out: bool) -> Ev {
    Ev::Attach {
        cexless,
        live,
        same_out,
    }
}

/// Состояние «Р, прикреплена» (живой BSC после первой подписки). Ошибок нет.
fn r_attached() -> State {
    let mut s = State::default();
    assert_eq!(
        step(&mut s, attach(false, true, false)),
        (Act::Nothing, Some(Note::NotStarted))
    );
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
    subscribed(&mut s, true);
    assert_eq!(s.mode, Mode::R);
    s
}

#[test]
fn g5_held_subscription_detach_then_stop_is_no() {
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    // Решение 196: подписка держится — список ≠ ∅ пересобирается как сейчас.
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
    subscribed(&mut s, true);
    assert_eq!(
        step(&mut s, Ev::Empty { live: true }),
        (Act::StopMarket { then_p: false }, None)
    );
    assert_eq!(s.mode, Mode::No);
}

#[test]
fn t1g_dex_off_on_while_held_then_stop_is_p() {
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    // Р4-Н1: attach в Р — attached = да, ничего не запускать.
    assert_eq!(
        step(&mut s, attach(false, true, true)),
        (Act::Nothing, None)
    );
    assert_eq!((s.mode, s.attached), (Mode::R, true));
    assert_eq!(
        step(&mut s, Ev::Empty { live: true }),
        (
            Act::StopMarket { then_p: true },
            Some(Note::StartedAfterStop)
        )
    );
    assert_eq!(s.mode, Mode::P);
}

#[test]
fn g6_g7_handover() {
    let mut s = State::default();
    step(&mut s, attach(true, true, false));
    assert_eq!(step(&mut s, Ev::List), (Act::Handover, None));
    assert_eq!(handed(&mut s, false), Note::Returned);
    assert_eq!(s.mode, Mode::P);
    assert_eq!(step(&mut s, Ev::List), (Act::Handover, None));
    assert_eq!(handed(&mut s, true), Note::Handed);
    assert_eq!(s.mode, Mode::R);
    // П → Р → П: остановка рынка у прикреплённой живой площадки.
    assert_eq!(
        step(&mut s, Ev::Empty { live: true }).0,
        Act::StopMarket { then_p: true }
    );
    assert_eq!(s.mode, Mode::P);
}

#[test]
fn wait_then_attach_cexless_is_p() {
    let mut s = State::default();
    assert_eq!(
        step(&mut s, attach(false, true, false)),
        (Act::Nothing, Some(Note::NotStarted))
    );
    assert_eq!(s.mode, Mode::Wait);
    // Биржи сети выключили до первой подписки — ядро шлёт attach(cexless) тем же каналом.
    assert_eq!(
        step(&mut s, attach(true, true, true)),
        (Act::Start, Some(Note::StartedNoCex))
    );
    assert_eq!(s.mode, Mode::P);
}

#[test]
fn not_started_only_when_live() {
    let mut s = State::default();
    assert_eq!(
        step(&mut s, attach(false, false, false)),
        (Act::Refuse, None)
    );
    assert_eq!((s.mode, s.told_wait, s.attached), (Mode::No, false, false));
    assert_eq!(
        step(&mut s, attach(false, true, true)),
        (Act::Nothing, Some(Note::NotStarted))
    );
}
