//! Файл: tests/nocex_579_step.rs
//! Что делает: решение 579, этап 1 (проект рев.6, заметки судьи — nocex/design.md §1, §5, §7) — чистая логика автомата
//! Площадки DEX (resubscribe::place::step): Т1б, Т1в, гонки Г1, Г3, Г4, Г8, И4, И6. Остальные гонки —
//! tests/nocex_579_step_races.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::resubscribe::place.

use arb::venues::bsc_dex::resubscribe::place::{Act, Ev, Mode, Note, State, step, subscribed};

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
fn g1_g8_no_cex_start_and_same_channel() {
    let mut s = State::default();
    assert_eq!(
        step(&mut s, attach(true, true, false)),
        (Act::Start, Some(Note::StartedNoCex))
    );
    assert_eq!(s.mode, Mode::P);
    // И4 / Г8: повтор attach тем же каналом — ни задач, ни записи.
    assert_eq!(step(&mut s, attach(true, true, true)), (Act::Nothing, None));
    // cexless стал false в П — П до списка ≠ ∅.
    assert_eq!(
        step(&mut s, attach(false, true, true)),
        (Act::Nothing, None)
    );
    assert_eq!(s.mode, Mode::P);
    // Другой канал — перезапуск задач без записи.
    assert_eq!(
        step(&mut s, attach(true, true, false)),
        (Act::Restart, None)
    );
    // Остановка рынка в П — ничего (stop снял бы кошельки Площадки).
    assert_eq!(step(&mut s, Ev::Empty { live: true }), (Act::Nothing, None));
    assert_eq!(step(&mut s, Ev::Detach), (Act::Stop, Some(Note::Stopped)));
    assert_eq!(s.mode, Mode::No);
}

#[test]
fn t1v_with_cex_waits_until_first_stop() {
    let mut s = State::default();
    assert_eq!(
        step(&mut s, attach(false, true, false)),
        (Act::Nothing, Some(Note::NotStarted))
    );
    assert_eq!(s.mode, Mode::Wait);
    // «не запущена» — один раз на процесс.
    assert_eq!(
        step(&mut s, attach(false, true, true)),
        (Act::Nothing, None)
    );
    // Остановка в ЖДЁТ — прежний stop, без перехода.
    assert_eq!(
        step(&mut s, Ev::Empty { live: true }),
        (Act::StopMarket { then_p: false }, None)
    );
    assert_eq!(s.mode, Mode::Wait);
    // Подписка не удалась — режим прежний; удалась — Р.
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
    subscribed(&mut s, false);
    assert_eq!(s.mode, Mode::Wait);
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
    subscribed(&mut s, true);
    assert_eq!(s.mode, Mode::R);
    // Р —список≠∅→ Р (пересборка, как сейчас).
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
}

#[test]
fn g3_cex_off_stop_starts_place() {
    let mut s = r_attached();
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
fn t1b_g4_dex_off_no_place_any_order() {
    // stop раньше detach: «жива» = нет → НЕТ, ни задач, ни «запущена».
    let mut s = r_attached();
    assert_eq!(
        step(&mut s, Ev::Empty { live: false }),
        (Act::StopMarket { then_p: false }, None)
    );
    assert_eq!(s.mode, Mode::No);
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    // detach раньше stop.
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    assert_eq!((s.mode, s.attached), (Mode::R, false));
    assert_eq!(
        step(&mut s, Ev::Empty { live: false }),
        (Act::StopMarket { then_p: false }, None)
    );
    assert_eq!(s.mode, Mode::No);
    // И6: attach выключенной площадки — НЕТ, отказ ядру (этап 2, Н1), без задач и без записей.
    let mut s = State::default();
    assert_eq!(
        step(&mut s, attach(true, false, false)),
        (Act::Refuse, None)
    );
    assert_eq!((s.mode, s.attached), (Mode::No, false));
}
