//! Файл: tests/lowload_583_facts.rs
//! Что делает: решение 583, часть A (Т-б1–Т-б4, Т-пл, Т-в8, Т-а) на записи маршрута CAKE routes_2026-10-29
//! (tests/route_common: шесть настоящих пулов, газ пробы 120 000 и чистые налоги записи) и налоге FLOKI 0,3 % (живой случай
//! 04.11, как tests/bsc_dex_pool_taxes.rs):
//! - Т-б1: входы вердикта из Disk-фактов (Acc::add) = входы свежих проб тех же итогов — вердикт тот же (Known, one_share,
//!   zero, Failed, «не измерены»); свежий откат или налог выше — Disk снимается (conflicts); равный — нет;
//! - Т-б3: Disk-факт после срока select не берёт (причина), до срока — берёт; cycle_grade — «ждёт»;
//! - Т-б2: обход Disk-фактов — все монеты, истёкшие, ближайший срок (сон цикла налогов);
//! - Т-б4, И1: свежий откат ставит origin Probe, подъём его не перетирает; карта писателя — последний побеждает;
//! - Т-пл: площадка без check.facts_max_age_s — не включено, писателю ничего;
//! - Т-в8: итоги вселенной (peer) без настройки не пишут (с ней — решение 631, tests/lowload_631_universe_facts.rs); рыночный Disk-факт читают с тем же сроком;
//! - Т-а: тождество — смена версии плана или исполнителя даёт «не совпало» (проверено только логикой: байтов кода в
//!   записи нет; хэши EXTCODEHASH с подменой кода — Т-и, tests/lowload_583_review.rs).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check::{facts_*, pool_taxes, state}, quote}.

mod route_common;

use std::str::FromStr;

use chrono::{Duration, Utc};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::facts_disk::{self, Out, Taxes};
use arb::venues::bsc_dex::check::facts_use::{self, Acc, Origin};
use arb::venues::bsc_dex::check::state::Checks;
use arb::venues::bsc_dex::check::{facts_record, facts_restore, pool_taxes};
use arb::venues::bsc_dex::quote::{cycle_grade, select};

use route_common::{CAKE_USDT_PCS, clean_taxes};

/// Налог FLOKI 0,3 % на обмен (живой случай 04.11).
fn floki() -> Taxes {
    let t = Decimal::from_str("0.3").unwrap();
    Taxes { one_share_only: false, buy_pct: t, sell_pct: Some(t), transfer_pct: Decimal::ZERO }
}

fn ok(t: Option<Taxes>, single: bool) -> Out {
    Out::Ok { gas_buy: 120_000, gas_approve_buy: 0, gas_sell: Some(120_000), gas_approve_sell: Some(0), wrap: None, taxes: t, single, miss: None }
}

#[test]
fn disk_inputs_equal_fresh_inputs() {
    let clean = Taxes::of(&clean_taxes());
    let outs = [ok(Some(clean.clone()), false), ok(Some(floki()), false), ok(None, false)];
    let mut disk = Acc::default();
    outs.iter().for_each(|o| disk.add(o, "pancakeswap_v3"));
    let fresh = vec![clean.to_mem(), floki().to_mem()];
    assert_eq!(disk.measured, fresh);
    assert!(disk.zero);
    let a = pool_taxes::outcome(&disk.measured, disk.zero, &disk.misses, (vec![], vec![], vec![]), &[]);
    let b = pool_taxes::outcome(&fresh, true, &[], (vec![], vec![], vec![]), &[]);
    assert_eq!(a, b, "вердикт по Disk = вердикт по тем же свежим входам");
    let mut gone = Acc::default();
    gone.add(&Out::Gone { unmeasured: false, text: "покупка откатилась".into() }, "pancakeswap_v2");
    gone.add(&Out::Gone { unmeasured: true, text: "пара отклонила".into() }, "pancakeswap_v2");
    assert_eq!(gone.failed, vec!["pancakeswap_v2: покупка откатилась".to_string()]);
    assert_eq!(gone.unmeasured, vec!["пара отклонила".to_string()]);
    let mut one = Acc::default();
    one.add(&ok(Some(Taxes { one_share_only: true, ..clean.clone() }), true), "x");
    assert_eq!((one.single.len(), one.measured.len()), (1, 0), "одна акция — в single");
}

#[test]
fn fresh_rollback_or_higher_tax_drops_disk() {
    let disk = [std::sync::Arc::new(fact(ok(Some(Taxes::of(&clean_taxes())), false)))];
    let mut same = Acc::default();
    same.add(&ok(Some(Taxes::of(&clean_taxes())), false), "x");
    assert!(!same.conflicts(&disk), "свежий налог равен — Disk остаётся");
    let mut higher = Acc::default();
    higher.add(&ok(Some(floki()), false), "x");
    assert!(higher.conflicts(&disk), "свежий налог FLOKI выше Disk — снять");
    let mut back = Acc::default();
    back.add(&Out::Gone { unmeasured: false, text: "откат".into() }, "x");
    assert!(back.conflicts(&disk), "свежий откат — снять (ловушка)");
}

fn fact(out: Out) -> facts_disk::Fact {
    facts_disk::Fact { v: facts_disk::FORMAT, at: Utc::now(), block: 1, id: Default::default(), out }
}

#[tokio::test]
async fn expired_disk_not_in_select_and_scan() {
    let p = route_common::parts().await;
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let e = p.registry.get(&r).unwrap();
    let q = p.quoting();
    let (now, hour) = (Utc::now(), Duration::seconds(3600));
    p.checks.update_pool(&r, |f| f.origin = Some(Origin::Disk { at: now, block: 1, expires: now + hour }));
    assert!(select::usable(&q, &e, Side::Buy, 18).is_ok(), "до срока — в котировке");
    let (all, gone, next) = facts_use::scan(&p.checks, |x| p.registry.get(x).map(|e| e.coin));
    assert_eq!((all, gone.len(), next), (vec![e.coin], 0, Some(now + hour)));
    p.checks.update_pool(&r, |f| f.origin = Some(Origin::Disk { at: now - hour, block: 1, expires: now }));
    let q = p.quoting();
    let why = select::usable(&q, &e, Side::Buy, 18).unwrap_err();
    assert!(why.contains(facts_use::NAME), "{why}");
    let facts = p.checks.pool_arc(&r);
    assert_eq!(cycle_grade::grade(&p.ctx, &e, &facts, Side::Buy), Ok(cycle_grade::WAIT));
    let (_, gone, _) = facts_use::scan(&p.checks, |x| p.registry.get(x).map(|e| e.coin));
    assert_eq!(gone, vec![(r.clone(), e.coin)], "истёкший — сразу на пробу");
}

#[tokio::test]
async fn probe_wins_and_writer_keeps_last() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let e = p.registry.get(&r).unwrap();
    // Т-пл: настройки нет — не включено, писателю ничего.
    facts_restore::step(&pp);
    facts_record::gone(&p.ctx, &p.checks, &e, (false, "откат".into()), 7);
    assert!(!p.checks.facts().on() && p.checks.facts().writer.is_empty());
    assert_eq!(facts_record::origin(&p.checks, 7), None, "М2: без настройки origin не ставится (память как раньше)");
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(facts_use::NAME, v, Some(json!(3600)), "тест").await.unwrap();
    facts_restore::step(&pp);
    assert!(p.checks.facts().on());
    facts_record::gone(&p.ctx, &p.checks, &e, (false, "откат".into()), 8);
    facts_record::gone(&p.ctx, &p.checks, &e, (true, "не измерены".into()), 9);
    assert_eq!(p.checks.facts().writer.len(), 1, "последний побеждает");
    // М2: origin Probe ставит та же правка, что пишет итог пробы (taxes_one.rs) — здесь её повторяем.
    let o = facts_record::origin(&p.checks, 9);
    p.checks.update_pool(&r, |f| f.origin = o);
    assert!(matches!(p.checks.pool_arc(&r).origin, Some(Origin::Probe { block: 9, .. })));
    // И1: подъём поверх свежей пробы (Ok или откат) — не поднят.
    let mut f = (*p.checks.pool_arc(&r)).clone();
    let disk = Origin::Disk { at: Utc::now(), block: 1, expires: Utc::now() + Duration::seconds(60) };
    assert!(!facts_record::restore_one(&mut f, &ok(None, false), disk));
    f.origin = None;
    assert!(facts_record::restore_one(&mut f, &ok(Some(floki()), false), disk));
    assert_eq!((f.gas_buy, f.taxes, f.origin), (Some(120_000), Some(floki().to_mem()), Some(disk)));
}

#[tokio::test]
async fn universe_reads_market_disk_and_does_not_write_when_unset() {
    let p = route_common::parts().await;
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let e = p.registry.get(&r).unwrap();
    let now = Utc::now();
    p.checks.update_pool(&r, |f| f.origin = Some(Origin::Disk { at: now, block: 1, expires: now }));
    let uni = Checks::with_peer(p.checks.clone());
    assert!(facts_use::fresh(&uni.pool_arc(&r)).is_err(), "тот же срок у вселенной");
    facts_record::gone(&p.ctx, &uni, &e, (false, "откат".into()), 1);
    assert!(uni.facts().writer.is_empty(), "без настройки вселенная не пишет (с настройкой — tests/lowload_631_universe_facts.rs)");
}

#[tokio::test]
async fn identity_changes_with_plan_or_executor() {
    let p = route_common::parts().await;
    let e = p.registry.get(&PoolRef::Contract(CAKE_USDT_PCS)).unwrap();
    let id = facts_disk::ident(&p.ctx, &e);
    assert_eq!(id.plan, facts_disk::PLAN);
    assert_eq!(facts_disk::contracts(&e), vec![CAKE_USDT_PCS]);
    let mut other = id.clone();
    other.plan += 1;
    assert_ne!(id, other, "другой план пробы — не совпало");
    let mut exec = id.clone();
    exec.version = Some("v6".into());
    assert_ne!(id, exec, "другая версия исполнителя — не совпало");
}
