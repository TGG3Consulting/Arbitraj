//! Файл: tests/lowload_631_universe_facts.rs
//! Что делает: решение 631 (а) — факты пробы вселенной DEX ↔ DEX на диске (окружение — tests/universe_facts_common):
//! - вселенная пишет факт своего пула настоящим писателем (facts_writer::start) и после «перезапуска» (новые Checks) поднимает
//!   его: в проходе он уже годен;
//! - ключи подъёма раздельные: после вселенной рынок поднимает своё, и рынок не берёт чужой пул, вселенная — рыночный;
//! - без check.facts_max_age_s — ни записи, ни подъёма.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, universe_facts_common}, arb::venues::bsc_dex::check::facts_*.

mod route_common;
mod universe_facts_common;

use chrono::{Duration, Utc};

use arb::venues::bsc_dex::check::facts_use::{self, Origin};
use arb::venues::bsc_dex::check::{facts_record, facts_restore, facts_writer};
use arb::venues::bsc_dex::pools::listen::Pools;

use universe_facts_common::{MARKET, OWN, age, fact, fresh, on_disk, save, two};

#[tokio::test]
async fn universe_writes_own_pool_and_restores_it() {
    let (p, _market, uni) = two().await;
    let e = uni.reg.get(&OWN).unwrap();
    // Настройки нет — на диск ничего.
    facts_restore::step(&uni);
    facts_record::gone(&uni.ctx, &uni.checks, &e, (false, "откат".into()), 7);
    assert!(uni.checks.facts().writer.is_empty(), "без настройки вселенная не пишет");
    age(&p, Some(3600)).await;
    facts_restore::step(&uni);
    facts_record::gone(&uni.ctx, &uni.checks, &e, (false, "откат".into()), 8);
    let writer = facts_writer::start(&uni);
    let saved = async {
        while on_disk(&p, &OWN).await.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), saved).await.expect("факт вселенной на диске");
    drop(writer);
    let f = on_disk(&p, &OWN).await.unwrap();
    assert_eq!((f.block, f.id.coin), (8, Some(e.coin)));
    // «Перезапуск»: новые итоги вселенной, факт — с диска.
    let again = Pools { checks: fresh(&p), ..uni.clone() };
    facts_restore::step(&again);
    facts_restore::restore(&again).await;
    assert!(matches!(again.checks.pool_arc(&OWN).origin, Some(Origin::Disk { block: 8, .. })), "поднят");
    assert!(facts_use::skip(&again.checks.pool_arc(&OWN), again.checks.facts(), &OWN, true).is_some(), "в первом проходе не пробуется");
}

#[tokio::test]
async fn market_restores_after_universe_and_each_takes_its_pools() {
    let (p, market, uni) = two().await;
    age(&p, Some(3600)).await;
    let at = Utc::now() - Duration::seconds(600);
    // Рыночная строка — как её писала сборка до решения 631 (без монеты): рынок её берёт.
    let mut mine = fact(&p, &market.reg.get(&MARKET).unwrap(), at, 91_000);
    mine.id.coin = None;
    save(&p, &MARKET, &mine).await;
    save(&p, &OWN, &fact(&p, &uni.reg.get(&OWN).unwrap(), at, 92_000)).await;
    facts_restore::step(&uni);
    facts_restore::restore(&uni).await;
    assert!(uni.checks.facts().fact(&MARKET).is_none(), "рыночный пул вселенная не поднимает");
    assert_eq!(uni.checks.facts().fact(&OWN).map(|f| f.at), Some(at));
    assert_eq!(uni.checks.pool_arc(&MARKET).gas_buy, Some(120_000), "и видит рыночный факт");
    facts_restore::step(&market);
    facts_restore::restore(&market).await;
    assert_eq!(market.checks.facts().fact(&MARKET).map(|f| f.at), Some(at), "подъём рынка после вселенной не пропущен");
    assert_eq!(market.checks.pool_arc(&MARKET).gas_buy, Some(91_000));
    assert!(market.checks.facts().fact(&OWN).is_none(), "пул вселенной рынок не поднимает");
    assert_eq!(uni.checks.pool_arc(&OWN).gas_buy, Some(92_000));
}
