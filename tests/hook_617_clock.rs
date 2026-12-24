//! Файл: tests/hook_617_clock.rs
//! Что проверяет: решение 617 — срок «проходит» пула с крючком и весть о смене кода:
//! 1. проход длиннее интервала (check/pass_clock.rs): факт держится весь идущий проход, паузу в интервал после него и весь
//!    следующий — рабочий пул по кругу не закрывается; пауза считается от конца прохода (check/pass_cycle.rs, исходник); пул, который дальше два прохода не перепробовали, закрывается; прерванный проход прежних длин не забывает;
//! 2. смена кода закрывает сразу, и посреди прохода;
//! 3. смену видит каждый проверяющий — рынок и вселенная, пробы и замер влияния (check/hook_news.rs); то же событие второй раз
//!    уже прочитанное не закрывает (check/hook_code.rs suspect).
//!
//! От чего зависит: check/{pass_clock, hook_code, hook_news}.rs, exec/executor/pool_pass.rs. Сети и узла нет; у каждого теста
//! своя площадка — снимки общие на процесс.

use std::time::{Duration, Instant};

use alloy_primitives::{Address, B256};

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::check::hook_code::{self, Ident, News};
use arb::venues::bsc_dex::check::hook_news::Cursor;
use arb::venues::bsc_dex::check::pass_clock::{Bound, Clock};
use arb::venues::bsc_dex::exec::executor::pool_pass::{self, Fact, Kind, State};

const X: Address = Address::repeat_byte(0x17);
const HOOK: Address = Address::repeat_byte(0xc0);
const EVERY: Duration = Duration::from_millis(40);

fn ident(code: u8) -> Ident {
    Ident { hook: HOOK, code: B256::repeat_byte(code), implementation: Address::ZERO, beacon: Address::ZERO, logic: B256::ZERO }
}

fn pool() -> PoolRef {
    PoolRef::Contract(Address::repeat_byte(0x70))
}

/// Проба прошла сейчас.
fn passed(clock: Clock, code: u8) {
    let hook = Some(Bound { clock, ident: ident(code), at: Instant::now() });
    pool_pass::put(clock.venue, X, &pool(), Fact { state: State::Passed, at: chrono::Utc::now(), block: None, hook });
}

fn open(clock: Clock) -> bool {
    pool_pass::kind_for(clock.venue, X, &pool(), true) == Some(Kind::Passed)
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[test]
fn pass_longer_than_the_interval_keeps_pools_open() {
    let c = Clock { venue: "x-617-long", universe: false };
    c.every(EVERY);
    hook_code::note(c.venue, ident(1));
    let first = c.begin();
    passed(c, 1);
    // Пять интервалов одного прохода: по двум настройкам факт давно бы вышел.
    sleep(200);
    assert!(open(c), "идёт первый проход");
    assert!(first.done() >= Duration::from_millis(200));
    sleep(40);
    assert!(open(c), "пауза в интервал между проходами");
    let second = c.begin();
    sleep(100);
    assert!(open(c), "идёт второй: до этого пула ещё не дошли");
    second.done();
    sleep(40);
    assert!(open(c));
    // Дальше узел быстрый, а пул перепробовать не удаётся: два коротких прохода — срок снова два интервала.
    c.begin().done();
    c.begin().done();
    assert!(!open(c), "не перепробован — закрыт");
    let src = std::fs::read_to_string("src/venues/bsc_dex/check/pass_cycle.rs").unwrap();
    let (full, pause) = (src.find("full(&p, &mut fresh").unwrap(), src.find("let until = tokio::time::Instant::now() + d;").unwrap());
    assert!(full < pause, "передышка узлу — от конца прохода");
    // Часы вселенной той же площадки — свои.
    assert_eq!(Clock { universe: true, ..c }.term(), Duration::ZERO);
}

#[test]
fn interrupted_pass_does_not_forget_the_long_one() {
    let c = Clock { venue: "x-617-cut", universe: false };
    c.every(EVERY);
    let long = c.begin();
    sleep(200);
    long.done();
    for _ in 0..3 {
        drop(c.begin());
    }
    assert!(c.term() >= Duration::from_millis(400), "{:?}", c.term());
    c.begin().done();
    c.begin().done();
    assert!(c.term() < Duration::from_millis(400), "{:?}", c.term());
    // Новая подписка начала проход, пока прежняя задача свой ещё не отпустила: идущий проход не потерян.
    let old = c.begin();
    let _new = c.begin();
    drop(old);
    sleep(200);
    assert!(c.term() >= Duration::from_millis(400), "{:?}", c.term());
}

#[test]
fn changed_code_closes_inside_a_pass() {
    let c = Clock { venue: "x-617-code", universe: false };
    c.every(Duration::from_secs(3600));
    hook_code::note(c.venue, ident(1));
    let _pass = c.begin();
    passed(c, 1);
    assert!(open(c));
    // Событие обновления — закрыт до чтения; прочитан новый код — закрыт до новой пробы.
    hook_code::suspect(c.venue, HOOK, (10, 1));
    assert!(!open(c));
    assert_eq!(hook_code::note(c.venue, ident(2)), News::Changed(ident(1)));
    assert!(!open(c));
    passed(c, 2);
    assert!(open(c));
    // То же событие от второго слушателя (вселенная) прочитанное не закрывает; более позднее — закрывает.
    hook_code::suspect(c.venue, HOOK, (10, 1));
    assert!(open(c));
    hook_code::suspect(c.venue, HOOK, (10, 2));
    assert!(!open(c));
}

#[tokio::test]
async fn every_checker_hears_the_change() {
    let venue = "x-617-news";
    hook_code::note(venue, ident(1));
    let (mut market, mut universe) = (Cursor::new(venue), Cursor::new(venue));
    assert!(market.take().is_empty(), "первое чтение — не смена");
    hook_code::note(venue, ident(2));
    assert_eq!(hook_code::note(venue, ident(2)), News::Same, "второй прочитал то же");
    assert_eq!(market.next().await.into_iter().collect::<Vec<_>>(), [HOOK]);
    assert!(market.take().is_empty(), "один раз");
    assert_eq!(universe.take().into_iter().collect::<Vec<_>>(), [HOOK]);
    // Смена на чужой площадке — не весть.
    let other = "x-617-other";
    hook_code::note(other, ident(1));
    hook_code::note(other, ident(3));
    assert!(market.take().is_empty() && universe.take().is_empty());
}
