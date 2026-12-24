//! Файл: tests/hook_617_clock.rs
//! Что проверяет: решение 617 — срок «проходит» пула с крючком и весть о смене кода:
//! 1. проход длиннее интервала (check/pass_clock.rs): факт держится весь идущий проход, паузу в интервал после него и весь
//!    следующий — рабочий пул по кругу не закрывается; пауза считается от конца прохода (check/pass_cycle.rs, исходник); пул,
//!    который дальше два прохода не перепробовали, закрывается; прерванный проход прежних циклов не забывает;
//! 2. интервал уменьшили на лету: пауза прерывается (pass_cycle.rs resized), и до новой пробы пулы открыты;
//! 3. смена кода закрывает сразу, и посреди прохода;
//! 4. смену видит каждый проверяющий — рынок и вселенная, пробы и замер влияния (check/hook_news.rs); то же событие второй раз
//!    уже прочитанное не закрывает (check/hook_code.rs suspect).
//!
//! От чего зависит: check/{pass_clock, pass_cycle, hook_code, hook_news}.rs, exec/executor/pool_pass.rs, route_common. Время
//! проходов — управляемое (tokio start_paused, advance): сна нет. Сети и узла нет; у каждого теста своя площадка — снимки
//! общие на процесс.

mod route_common;

use std::time::Duration;

use alloy_primitives::{Address, B256};
use futures_util::FutureExt;
use serde_json::json;
use tokio::time::{Instant, advance};

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::hook_code::{self, Ident, News};
use arb::venues::bsc_dex::check::hook_news::Cursor;
use arb::venues::bsc_dex::check::pass_clock::{Bound, Clock};
use arb::venues::bsc_dex::check::pass_cycle;
use arb::venues::bsc_dex::exec::executor::pool_pass::{self, Fact, Kind, State};

const X: Address = Address::repeat_byte(0x17);
const HOOK: Address = Address::repeat_byte(0xc0);
const MIN: Duration = Duration::from_secs(60);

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

#[tokio::test(start_paused = true)]
async fn pass_longer_than_the_interval_keeps_pools_open() {
    let c = Clock { venue: "x-617-long", universe: false };
    c.every(MIN);
    hook_code::note(c.venue, ident(1));
    let first = c.begin();
    passed(c, 1);
    // Пять интервалов одного прохода: по двум настройкам факт давно бы вышел.
    advance(MIN * 5).await;
    assert!(open(c), "идёт первый проход");
    assert_eq!(first.done(), MIN * 5);
    advance(MIN).await;
    assert!(open(c), "пауза в интервал между проходами");
    let second = c.begin();
    advance(MIN * 5).await;
    assert!(open(c), "идёт второй: до этого пула ещё не дошли");
    second.done();
    // Дальше узел быстрый, а пул перепробовать не удаётся: два коротких цикла — срок снова два интервала.
    for _ in 0..2 {
        advance(MIN).await;
        c.begin().done();
    }
    assert_eq!(c.term(), MIN * 2);
    assert!(!open(c), "не перепробован — закрыт");
    let src = std::fs::read_to_string("src/venues/bsc_dex/check/pass_cycle.rs").unwrap();
    let (full, pause) = (src.find("full(&p, &mut fresh").unwrap(), src.find("let until = tokio::time::Instant::now() + d;").unwrap());
    assert!(full < pause, "передышка узлу — от конца прохода");
    // Часы вселенной той же площадки — свои.
    assert_eq!(Clock { universe: true, ..c }.term(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn interrupted_pass_does_not_forget_the_long_one() {
    let c = Clock { venue: "x-617-cut", universe: false };
    c.every(MIN);
    let long = c.begin();
    advance(MIN * 5).await;
    long.done();
    for _ in 0..3 {
        drop(c.begin());
    }
    assert_eq!(c.term(), MIN * 12);
    c.begin().done();
    c.begin().done();
    assert_eq!(c.term(), MIN * 2);
    // Новая подписка начала проход, пока прежняя задача свой ещё не отпустила: идущий проход не потерян.
    let old = c.begin();
    advance(MIN).await;
    let _new = c.begin();
    drop(old);
    advance(MIN * 5).await;
    assert_eq!(c.term(), MIN * 12);
}

/// Интервал час → 5 минут на 40-й минуте паузы: проход начинается сразу, и пулы открыты до новой пробы.
#[tokio::test(start_paused = true)]
async fn shorter_interval_does_not_close_pools_at_once() {
    let c = Clock { venue: "x-617-less", universe: false };
    c.every(MIN * 60);
    hook_code::note(c.venue, ident(1));
    let first = c.begin();
    passed(c, 1);
    advance(MIN).await;
    first.done();
    advance(MIN * 40).await;
    let second = c.begin();
    c.every(MIN * 5);
    assert!(open(c), "первая же проба с новым интервалом срока старых фактов не отнимает");
    advance(MIN).await;
    assert!(open(c));
    passed(c, 1);
    second.done();
    // Дальше — по новому интервалу.
    advance(MIN * 5).await;
    let third = c.begin();
    assert!(open(c));
    third.done();
    assert_eq!(c.term(), MIN * 12, "два последних цикла: 1 + 5 и 0 + 5 минут");
}

#[tokio::test]
async fn changed_interval_interrupts_the_pause() {
    let p = route_common::parts().await;
    let name = "hooks.recheck_interval_s";
    let set = async |k: &str, scope: Scope, s: u64| p.ctx.settings.set(k, scope, Some(json!(s)), "тест").await.unwrap();
    set(name, Scope::Global, 3600).await;
    let mut changes = p.ctx.watch(vec![name.into()]);
    let hour = MIN * 60;
    set("smart.max_splits", Scope::Venue("bsc_dex".into()), 4).await;
    set(name, Scope::Global, 3600).await;
    assert!(pass_cycle::resized(&p.ctx, &mut changes, hour).now_or_never().is_none(), "тот же интервал — пауза идёт");
    set(name, Scope::Global, 300).await;
    pass_cycle::resized(&p.ctx, &mut changes, hour).await;
}

#[tokio::test(start_paused = true)]
async fn changed_code_closes_inside_a_pass() {
    let c = Clock { venue: "x-617-code", universe: false };
    c.every(MIN * 60);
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
