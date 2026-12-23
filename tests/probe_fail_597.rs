//! Файл: tests/probe_fail_597.rs
//! Что делает: решение 597 (check/probe_fail.rs) — пул, проба которого не даёт замера, вне отбора кругов:
//! - T-E6: KyberSwap Elastic (запись kyber_ethereum.json: квотер отвечает) — пути исполнения нет: метку ставит
//!   probe_exec.rs, причина сразу; прочие ошибки метки не дают;
//! - T-E7: запись routes_2026-10-29 — откат → ждёт; повтор на том же блоке → ждёт; на другом → вне отбора с причиной;
//!   удачная проба → снова годен;
//! - T-E8: «не по ABI» и помеха счёт не меняют; T-E9: откат с диска — ждёт, перезапуск сам пул не исключает;
//! - Р8, Р9, И2: шага нет у сверенной v4 → вне отбора; развернули v5, сменили настройку или версия не сверена → ждёт.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common. Моков нет.

mod route_common;

use alloy_primitives::{Address, U256};
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use arb::core::types::{PoolRef, Side};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::facts_disk::Out;
use arb::venues::bsc_dex::check::facts_use::Origin;
use arb::venues::bsc_dex::check::probe_fail::{self, ABI_BALANCE, ABI_QUOTE, NoPath, no_path, refusal, revert, watch};
use arb::venues::bsc_dex::check::state::PoolFacts;
use arb::venues::bsc_dex::check::{facts_record, probe_exec};
use arb::venues::bsc_dex::exec::executor::code::Version;
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::cycle_grade::{GOOD, Tier, WAIT, grade};

use route_common::CAKE_USDT_UNI;

const WHY: &str = "покупка откатилась: SafeERC20: low-level call failed";
const EXECUTOR: &str = "0x1111111111111111111111111111111111111111";

fn uni(p: &Parts) -> Entry {
    p.registry.get(&PoolRef::Contract(CAKE_USDT_UNI)).unwrap()
}

fn tier(p: &Parts, f: &PoolFacts) -> Tier {
    grade(&p.ctx, &uni(p), f, Side::Buy)
}

/// Версия исполнителя кошелька, как после сверки кода (onchain.rs); None — не сверена.
async fn version(p: &Parts, v: Option<&str>) {
    route_common::executor(p, EXECUTOR).await;
    let a = p.ctx.settings.accounts();
    let id = a.wallets().into_iter().find(|w| w.name == "тест").unwrap().id;
    a.set_executor_version(&id, EXECUTOR, v.map(Into::into), None, "тест").await.unwrap();
}

/// Пул записи KyberSwap Elastic Ethereum под видом `kind`.
fn kyber(p: &Parts, kind: &str) -> Entry {
    let doc: Value = serde_json::from_str(include_str!("data/first_run_dex_2026-11-26/kyber_ethereum.json")).unwrap();
    let pool = &doc["groups"]["kyberswap_elastic"]["pools"][0];
    assert!(pool["quotes"].as_array().unwrap().iter().any(|q| q["out"] != "0"), "квотер отвечает");
    let addr = |v: &Value| v.as_str().unwrap().parse::<Address>().unwrap();
    let mut e = uni(p);
    e.family = families::make("kyberswap_elastic", kind).unwrap();
    e.pool.reference = PoolRef::Contract(addr(&pool["pool"]));
    (e.pool.token0, e.pool.token1) = (addr(&pool["tokens"][0]), addr(&pool["tokens"][1]));
    (e.coin, e.usdt) = (e.pool.token0, e.pool.token1);
    e
}

#[tokio::test]
async fn pool_without_an_execution_path_is_out_at_once() {
    let p = route_common::parts().await;
    let e = kyber(&p, "kyber_elastic");
    let order = Order { token_in: e.usdt, token_out: e.coin, amount_in: U256::from(1u8), min_out: U256::from(1u8) };
    let (got, path) = watch(probe_exec::part(&p.ctx, &e, order, Address::ZERO, 0)).await;
    let err = got.unwrap_err();
    assert_eq!((err.code, path), (ErrorCode::NoRoute, Some(NoPath::Kind)));
    let mut f = PoolFacts::default();
    assert!(no_path(&mut f, &err.message, 1, path.unwrap()));
    assert!(!no_path(&mut f, &err.message, 2, path.unwrap()), "то же самое — факт не пишется заново");
    assert!(refusal(&p.ctx, &e, &f).unwrap().contains("ни шага исполнителя"));
    // Вид DEX сменили на вид с шагом — прежняя причина не действует.
    assert_eq!(refusal(&p.ctx, &kyber(&p, "kyber_elastic_v5"), &f), None);
    // Ошибка пробы без метки (NoRoute по другой причине) — не «нет пути»; вне watch метка ничего не делает.
    let (_, path) = watch(async { p.ctx.err(ErrorCode::NoRoute, "недостаточно средств кошелька для пробы") }).await;
    assert_eq!(path, None);
    probe_exec::no_path(&p.ctx, &e);
}

#[tokio::test]
async fn two_reverts_on_different_blocks_exclude_the_pool() {
    let p = route_common::parts().await;
    let good = PoolFacts::clone(&p.checks.pool_arc(&PoolRef::Contract(CAKE_USDT_UNI)));
    assert_eq!(tier(&p, &good), Ok(GOOD));
    let mut f = good.clone();
    revert(&mut f, WHY, 100, None);
    assert!(f.taxes.is_none());
    assert_eq!(tier(&p, &f), Ok(WAIT));
    revert(&mut f, WHY, 100, None);
    assert_eq!(tier(&p, &f), Ok(WAIT), "две пробы на одном блоке — одна");
    // Не по ABI и помеха (факт не трогает) — счёт прежний.
    revert(&mut f, ABI_QUOTE, 101, None);
    revert(&mut f, ABI_BALANCE, 102, None);
    assert_eq!((tier(&p, &f), f.probe_fail.as_ref().unwrap().count), (Ok(WAIT), 1));
    revert(&mut f, WHY, 103, None);
    let why = tier(&p, &f).unwrap_err();
    assert!(why.contains("2 раза подряд") && why.contains(WHY), "{why}");
    // Удачная проба пишет probe_fail = None вместе с налогами.
    (f.taxes, f.probe_fail) = (good.taxes.clone(), None);
    assert_eq!(tier(&p, &f), Ok(GOOD));
}

#[tokio::test]
async fn revert_from_disk_waits_for_a_fresh_probe() {
    let p = route_common::parts().await;
    let mut f = PoolFacts::clone(&p.checks.pool_arc(&PoolRef::Contract(CAKE_USDT_UNI)));
    let now = Utc::now();
    let disk = Origin::Disk { at: now, block: 100, expires: now + Duration::hours(1) };
    let gone = Out::Gone { unmeasured: false, text: WHY.into() };
    assert!(facts_record::restore_one(&mut f, &gone, disk));
    let fail = f.probe_fail.clone().unwrap();
    assert_eq!((fail.why.as_str(), fail.count, fail.block), (WHY, 0, 100));
    assert_eq!(tier(&p, &f), Ok(WAIT));
    revert(&mut f, WHY, 100, None);
    assert_eq!(tier(&p, &f), Ok(WAIT), "первый свежий откат");
    revert(&mut f, WHY, 101, None);
    assert!(tier(&p, &f).is_err());
}

#[tokio::test]
async fn missing_step_is_bound_to_the_verified_executor_version() {
    let p = route_common::parts().await;
    let e = kyber(&p, "kyber_elastic_v5");
    let mark = async |p: &Parts| watch(async { probe_exec::no_path(&p.ctx, &e) }).await;
    version(&p, None).await;
    let (err, path) = mark(&p).await;
    assert_eq!((err.code, path), (ErrorCode::NoRoute, None), "версия не сверена — ждёт: {}", err.message);
    version(&p, Some("v4")).await;
    let (err, path) = mark(&p).await;
    assert!(matches!(path, Some(NoPath::Version { version: Version::V4, .. })), "{}", err.message);
    let mut f = PoolFacts::clone(&p.checks.pool_arc(&PoolRef::Contract(CAKE_USDT_UNI)));
    (f.taxes, f.gas_buy) = (None, None);
    assert!(no_path(&mut f, &err.message, 1, path.unwrap()));
    assert_eq!(tier(&p, &f), Err(err.message.clone()));
    // И2: причиной бывает настройка — после любой правки настроек пул снова ждёт, проба ставит метку заново.
    p.ctx.settings.set("dex.pool_enabled", Scope::Dex("kyberswap_elastic".into()), Some(json!(true)), "тест").await.unwrap();
    assert_eq!(tier(&p, &f), Ok(WAIT), "после правки настроек — проба сразу");
    let (err, path) = mark(&p).await;
    assert!(no_path(&mut f, &err.message, 2, path.unwrap()));
    assert!(tier(&p, &f).is_err());
    version(&p, Some("v5")).await;
    assert!(matches!(probe_fail::verified(&p.ctx), Some(NoPath::Version { version: Version::V5, .. })));
    assert_eq!(tier(&p, &f), Ok(WAIT), "после смены исполнителя — проба сразу");
}
