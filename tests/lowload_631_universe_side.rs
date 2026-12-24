//! Файл: tests/lowload_631_universe_side.rs
//! Что делает: решение 631 (а) — сторона пула и время замера (окружение — tests/universe_facts_common):
//! - строка на диске: новее — заменяет, старше — нет, из будущего (часы перевели назад) — заменяется; у пула с другой монетой
//!   строка рынка главнее; строка сборки до решения 631 (без монеты) — рыночная;
//! - опоздавшая проба (пока шла проба нативной обёртки, записана новая) не ложится ни в память, ни писателю;
//! - пул вселенной стал рыночным с другой монетой (реестр вселенной очищен): под рыночной записью — рыночные факты, не прежние
//!   свои; то же в снимке котировки;
//! - зеркально: запись своя, своих фактов нет, рынок держит пул с другой монетой — фактов нет; монета та же — рыночные.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, universe_facts_common}, arb::venues::bsc_dex::check::{facts_*, newest, state_peer}.

mod route_common;
mod universe_facts_common;

use std::time::Instant;

use chrono::{Duration, Utc};

use arb::storage::venue_state;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out, TokenGas};
use arb::venues::bsc_dex::check::{facts_merge, facts_record, facts_restore};

use route_common::{CAKE, USDT};
use universe_facts_common::{MARKET, OWN, age, fact, on_disk, save, two};

#[tokio::test]
async fn older_or_other_side_fact_does_not_spoil_market_row() {
    let (p, market, _uni) = two().await;
    let e = market.reg.get(&MARKET).unwrap();
    let now = Utc::now();
    let text = |f: &Fact| serde_json::to_string(f).unwrap();
    let (old, new) = (fact(&p, &e, now - Duration::seconds(60), 1), fact(&p, &e, now, 2));
    for who in [true, false] {
        assert!(facts_merge::pool(who, 3600, &text(&old), &text(&new)), "новее — заменяет");
        assert!(!facts_merge::pool(who, 3600, &text(&new), &text(&old)), "старше — нет");
    }
    // Тот же пул у вселенной другой стороной: монета — USDT.
    let other = |at| {
        let mut f = fact(&p, &e, at, 3);
        f.id.coin = Some(USDT);
        f
    };
    assert!(!facts_merge::pool(false, 3600, &text(&old), &text(&other(now))), "вселенная строку рынка не трогает");
    assert!(facts_merge::pool(false, 30, &text(&old), &text(&other(now))), "истёкшую — заменяет");
    assert!(facts_merge::pool(true, 3600, &text(&other(now)), &text(&old)), "рынок свою сторону пишет всегда");
    assert!(facts_merge::pool(false, 3600, "битая", &text(&old)));
    // Часы сервера перевели назад: строка из будущего не держится, новая проба её заменяет.
    let ahead = fact(&p, &e, now + Duration::seconds(7200), 4);
    for who in [true, false] {
        assert!(facts_merge::pool(who, 3600, &text(&ahead), &text(&new)), "время из будущего — заменяется");
    }
    let gas = |at| serde_json::to_string(&TokenGas { v: facts_disk::FORMAT, at, gas: 50_000 }).unwrap();
    assert!(facts_merge::gas(&gas(ahead.at), &gas(now)) && facts_merge::gas(&gas(old.at), &gas(now)));
    assert!(!facts_merge::gas(&gas(now), &gas(old.at)));
    // Строка сборки до решения 631 (без монеты) — рыночная.
    let mut before = old.clone();
    before.id.coin = None;
    assert!(!facts_merge::pool(false, 3600, &text(&before), &text(&new)));
    assert!(facts_merge::pool(true, 3600, &text(&before), &text(&new)));
    // И в базе: более старый факт остаётся за бортом.
    let id = serde_json::to_string(&MARKET).unwrap();
    for f in [&new, &old] {
        let row = vec![(id.clone(), text(f))];
        let rule = |o: &str, n: &str| facts_merge::pool(false, 3600, o, n);
        venue_state::merge_many(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, row, rule).await.unwrap();
    }
    assert_eq!(on_disk(&p, &MARKET).await, Some(new));
    // Факт с другой стороной рынок не поднимает: тождество не совпало.
    age(&p, Some(3600)).await;
    save(&p, &MARKET, &other(now)).await;
    facts_restore::step(&market);
    facts_restore::restore(&market).await;
    assert!(market.checks.facts().fact(&MARKET).is_none());
    assert!(market.checks.facts().stale(&e.coin), "монета — первой на пробу");
}

#[tokio::test]
async fn late_probe_does_not_reach_writer() {
    let (p, market, _uni) = two().await;
    age(&p, Some(3600)).await;
    facts_restore::step(&market);
    let e = market.reg.get(&MARKET).unwrap();
    let old = Instant::now();
    let new = old + std::time::Duration::from_millis(1);
    let c = &market.checks;
    // Прежняя проба записана в память и ждёт узел (обёртка); за это время новая откатилась.
    assert!(c.probed(&MARKET, old, |f| f.gas_buy = Some(1)));
    facts_record::reverted(&market.ctx, c, &e, (false, "новая".into()), (9, new));
    facts_record::reverted(&market.ctx, c, &e, (false, "старая".into()), (8, old));
    let (list, _) = c.facts().writer.copy();
    assert_eq!(list.len(), 1);
    assert!(list[0].1.block == 9 && matches!(&list[0].1.out, Out::Gone { text, .. } if text == "новая"));
    assert!(!c.facts().newest.pool(&MARKET, old, || unreachable!("диск — под той же сверкой")));
}

#[tokio::test]
async fn market_entry_never_gets_universe_side_facts() {
    let (p, _market, uni) = two().await;
    let u = p.universe();
    let own = uni.reg.get(&OWN).unwrap();
    u.checks.update_pool(&OWN, |f| (f.gas_buy, f.gas_sell) = (Some(1), Some(2)));
    assert_eq!(u.checks.pool_arc(&OWN).gas_buy, Some(1), "пул вселенной — её факты");
    // Реестр вселенной очищен (resubscribe_reread.rs), пул подписал рынок — другой стороной.
    u.reg.retain(|_| false);
    let mut other = own.clone();
    (other.coin, other.usdt) = (own.usdt, own.coin);
    p.registry.put(other);
    assert_ne!(u.reg.get(&OWN).unwrap().coin, own.coin);
    assert_eq!(u.checks.pool_arc(&OWN).gas_buy, Some(120_000), "запись рынка — факты рынка");
    assert_eq!(u.checks.pinned(&[CAKE], [&OWN]).pool_arc(&OWN).gas_buy, Some(120_000), "и в снимке");
    // Пул снова у вселенной — снова её факты.
    p.registry.retain(|e| e.pool.reference != OWN);
    u.reg.put(own);
    assert_eq!(u.checks.pool_arc(&OWN).gas_buy, Some(1));
    assert_eq!(u.checks.pinned(&[CAKE], [&OWN]).pool_arc(&OWN).gas_buy, Some(1));
}

#[tokio::test]
async fn own_entry_never_gets_market_side_facts() {
    let (p, _market, _uni) = two().await;
    let u = p.universe();
    let own = u.reg.get(&OWN).unwrap();
    let gas = || (u.checks.pool_arc(&OWN).gas_buy, u.checks.pinned(&[CAKE], [&OWN]).pool_arc(&OWN).gas_buy);
    assert_eq!(p.checks.pool_arc(&OWN).gas_buy, Some(120_000), "рыночные факты есть");
    // Рынок держит тот же пул с той же монетой — его факты годятся до своей пробы.
    p.registry.put(own.clone());
    assert!(!u.reg.is_peer(&OWN), "запись своя");
    assert_eq!(gas(), (Some(120_000), Some(120_000)));
    // С другой монетой — нет: ни газа, ни налогов, ни сверки; и в снимке.
    let mut other = own.clone();
    (other.coin, other.usdt) = (own.usdt, own.coin);
    p.registry.put(other);
    assert_eq!(gas(), (None, None));
    let f = u.checks.pool_arc(&OWN);
    assert!(f.taxes.is_none() && f.quoter.none(), "круг ждёт своей пробы");
    // Своя проба прошла — свои факты.
    assert!(u.checks.probed(&OWN, Instant::now(), |f| f.gas_buy = Some(5)));
    assert_eq!(gas(), (Some(5), Some(5)));
}
