//! Файл: tests/nocex_579_place.rs
//! Что делает: решение 579, этап 1 (проект nocex/design.md §1, §5, §7, §9) — автомат Площадки DEX:
//! (а) чистая логика автомата (resubscribe::place::step) — Т1б, Т1в, Т1г, гонки Г1, Г3–Г8, И4, И6;
//! (б) настоящая подписка адаптера (Subs) на настоящем Parts (SQLite настроек и журнала — route_common::ctx), без узла:
//!     Г1 — attach без бирж → П: задачи Площадки идут, одна запись «запущена (бирж сети нет)», повтор attach тем же
//!     каналом — ни записи, ни задач (И4); detach → НЕТ, задачи сняты, «остановлена»;
//!     И6 / Т1б — выключенная площадка (venue.enabled = нет): ни задач, ни записи «запущена», остановка рынка — без
//!     перехода;
//!     Т1в — у сети есть биржи: ЖДЁТ, задач нет, запись «не запущена» одна на процесс;
//!     Г7 — передача подписке не удалась (подписка падает до первого запроса к узлу: dex.chain не задана) — Площадка
//!     возвращена, задачи снова, без утечки.
//! Ждёт записи п. 5б (бинарник записи, этап 2): Т1а (голова идёт по записи), Т2 полный П→Р→П (нужна удачная рыночная
//! подписка на узле), Н2 с ошибкой после pools/market.rs:46 (нужен узел до market::subscribe).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, resubscribe::{Subs, place}}.

mod route_common;

use serde_json::json;
use tokio::sync::mpsc;

use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::resubscribe::Subs;
use arb::venues::bsc_dex::resubscribe::place::{Act, Ev, Mode, Note, State, handed, step, subscribed, text};

/// Шаг attach. Ошибок нет.
fn attach(cexless: bool, live: bool, same_out: bool) -> Ev {
    Ev::Attach { cexless, live, same_out }
}

/// Состояние «Р, прикреплена» (живой BSC после первой подписки). Ошибок нет.
fn r_attached() -> State {
    let mut s = State::default();
    assert_eq!(step(&mut s, attach(false, true, false)), (Act::Nothing, Some(Note::NotStarted)));
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
    subscribed(&mut s, true);
    assert_eq!(s.mode, Mode::R);
    s
}

#[test]
fn g1_g8_no_cex_start_and_same_channel() {
    let mut s = State::default();
    assert_eq!(step(&mut s, attach(true, true, false)), (Act::Start, Some(Note::StartedNoCex)));
    assert_eq!(s.mode, Mode::P);
    // И4 / Г8: повтор attach тем же каналом — ни задач, ни записи.
    assert_eq!(step(&mut s, attach(true, true, true)), (Act::Nothing, None));
    // cexless стал false в П — П до списка ≠ ∅.
    assert_eq!(step(&mut s, attach(false, true, true)), (Act::Nothing, None));
    assert_eq!(s.mode, Mode::P);
    // Другой канал — перезапуск задач без записи.
    assert_eq!(step(&mut s, attach(true, true, false)), (Act::Restart, None));
    // Остановка рынка в П — ничего (stop снял бы кошельки Площадки).
    assert_eq!(step(&mut s, Ev::Empty { live: true }), (Act::Nothing, None));
    assert_eq!(step(&mut s, Ev::Detach), (Act::Stop, Some(Note::Stopped)));
    assert_eq!(s.mode, Mode::No);
}

#[test]
fn t1v_with_cex_waits_until_first_stop() {
    let mut s = State::default();
    assert_eq!(step(&mut s, attach(false, true, false)), (Act::Nothing, Some(Note::NotStarted)));
    assert_eq!(s.mode, Mode::Wait);
    // «не запущена» — один раз на процесс.
    assert_eq!(step(&mut s, attach(false, true, true)), (Act::Nothing, None));
    // Остановка в ЖДЁТ — прежний stop, без перехода.
    assert_eq!(step(&mut s, Ev::Empty { live: true }), (Act::StopMarket { then_p: false }, None));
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
        (Act::StopMarket { then_p: true }, Some(Note::StartedAfterStop))
    );
    assert_eq!(s.mode, Mode::P);
}

#[test]
fn t1b_g4_dex_off_no_place_any_order() {
    // stop раньше detach: «жива» = нет → НЕТ, ни задач, ни «запущена».
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Empty { live: false }), (Act::StopMarket { then_p: false }, None));
    assert_eq!(s.mode, Mode::No);
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    // detach раньше stop.
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    assert_eq!((s.mode, s.attached), (Mode::R, false));
    assert_eq!(step(&mut s, Ev::Empty { live: false }), (Act::StopMarket { then_p: false }, None));
    assert_eq!(s.mode, Mode::No);
    // И6: attach выключенной площадки — ЖДЁТ без задач и без записей.
    let mut s = State::default();
    assert_eq!(step(&mut s, attach(true, false, false)), (Act::Nothing, None));
    assert_eq!(s.mode, Mode::Wait);
}

#[test]
fn g5_held_subscription_detach_then_stop_is_no() {
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    // Решение 196: подписка держится — список ≠ ∅ пересобирается как сейчас.
    assert_eq!(step(&mut s, Ev::List), (Act::Market, None));
    subscribed(&mut s, true);
    assert_eq!(step(&mut s, Ev::Empty { live: true }), (Act::StopMarket { then_p: false }, None));
    assert_eq!(s.mode, Mode::No);
}

#[test]
fn t1g_dex_off_on_while_held_then_stop_is_p() {
    let mut s = r_attached();
    assert_eq!(step(&mut s, Ev::Detach), (Act::Nothing, None));
    // Р4-Н1: attach в Р — attached = да, ничего не запускать.
    assert_eq!(step(&mut s, attach(false, true, true)), (Act::Nothing, None));
    assert_eq!((s.mode, s.attached), (Mode::R, true));
    assert_eq!(
        step(&mut s, Ev::Empty { live: true }),
        (Act::StopMarket { then_p: true }, Some(Note::StartedAfterStop))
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
    assert_eq!(step(&mut s, Ev::Empty { live: true }).0, Act::StopMarket { then_p: true });
    assert_eq!(s.mode, Mode::P);
}

/// Площадка bsc_dex: venue.enabled. Ошибок нет.
async fn enabled(p: &Parts, on: bool) {
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set("venue.enabled", v, Some(json!(on)), "тест").await.unwrap();
}

/// Сколько записей venue.heads с текстом `n` (повторы решения 155 — тоже записи). Ошибок нет.
async fn notes(p: &Parts, n: Note) -> usize {
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    all.iter()
        .filter(|e| e.kind == "venue.heads" && e.message == text(n))
        .map(|e| e.repeats.unwrap_or(1) as usize)
        .sum()
}

/// Есть ли любая запись «Площадка: запущена». Ошибок нет.
async fn any_started(p: &Parts) -> bool {
    notes(p, Note::StartedNoCex).await + notes(p, Note::StartedAfterStop).await > 0
}

#[tokio::test]
async fn real_g1_attach_detach() {
    let p = Parts::new(route_common::ctx().await);
    enabled(&p, true).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    let (st, n) = subs.place().snapshot();
    assert_eq!(st.mode, Mode::P);
    assert!(n > 0, "задачи Площадки идут");
    assert!(subs.place().is_p());
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    assert_eq!(subs.place().snapshot().1, n, "повтор attach — без новых задач");
    assert_eq!(notes(&p, Note::StartedNoCex).await, 1);
    subs.detach_place(&p).await.unwrap();
    assert_eq!(subs.place().snapshot(), (State { mode: Mode::No, attached: false, cexless: true, told_wait: false }, 0));
    assert_eq!(notes(&p, Note::Stopped).await, 1);
}

#[tokio::test]
async fn real_t1b_dex_off_no_tasks_no_started() {
    let p = Parts::new(route_common::ctx().await);
    enabled(&p, false).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    subs.detach_place(&p).await.unwrap();
    assert_eq!(subs.place().snapshot().1, 0);
    assert_eq!(subs.place().mode(), Mode::No);
    assert!(!any_started(&p).await);
}

#[tokio::test]
async fn real_t1v_with_cex_waits() {
    let p = Parts::new(route_common::ctx().await);
    enabled(&p, true).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    subs.attach_place(&p, tx.clone(), false).await.unwrap();
    subs.attach_place(&p, tx.clone(), false).await.unwrap();
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    assert_eq!(subs.place().mode(), Mode::Wait);
    assert_eq!(subs.place().snapshot().1, 0);
    assert_eq!(notes(&p, Note::NotStarted).await, 1);
    assert!(!any_started(&p).await);
}

#[tokio::test]
async fn real_g7_handover_failed_returns_place() {
    let p = Parts::new(route_common::ctx().await);
    enabled(&p, true).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    let n = subs.place().snapshot().1;
    let coin = arb::core::types::Asset { chain: None, ticker: "CAKE".into(), contract: Some(route_common::CAKE) };
    assert!(subs.subscribe(&p, vec![coin], tx.clone()).await.is_err());
    let (st, m) = subs.place().snapshot();
    assert_eq!(st.mode, Mode::P);
    assert_eq!(m, n, "задачи П снова, без утечки");
    assert_eq!(notes(&p, Note::Returned).await, 1);
    assert_eq!(notes(&p, Note::Handed).await, 0);
}
