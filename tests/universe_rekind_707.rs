//! Файл: tests/universe_rekind_707.rs
//! Что проверяет: решение 707 (Н1) — вид DEX сменился на ходу: во вселенной переподключаются только пулы этой DEX (настоящие
//! universe_attach.rs attach и universe_rekind.rs run на записи 46 пар Uniswap V2 Ethereum, tests/universe_attach_common): прежние
//! пачки погашены, записи и итоги проб прежнего вида сняты, пулы подключены с новым видом; чужая DEX не тронута; вид не менялся или
//! DEX выключена — ничего. Кто вызывает: cargo test.

mod route_common;
mod universe_attach_common;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_attach::{Sink, attach};
use arb::venues::bsc_dex::pools::{families, universe_pools, universe_rekind, universe_store};
use universe_attach_common::{entry, place, record, rows};

const DEX: &str = "uniswap_v2";

async fn set(p: &Parts, name: &str, v: Value) {
    p.ctx.settings.set(name, Scope::Dex(DEX.into()), Some(v), "тест").await.unwrap();
}

fn tasks(sink: &Sink) -> Vec<AbortHandle> {
    sink.tasks.lock().unwrap().iter().map(|t| t.abort_handle()).collect()
}

#[tokio::test]
async fn only_the_changed_dex_is_attached_again() {
    let p = place().await;
    let u = p.universe();
    let (rec, sink) = (record(), Sink::default());
    let list = rows(&rec);
    let (out, _events) = mpsc::channel(4096);
    let pools = universe_pools::build(&p, &u, out, None);
    let saved = list.iter().map(|x| (x.key(), serde_json::to_string(x).unwrap())).collect();
    universe_store::set_on(&p.ctx, saved).await.unwrap();
    assert_eq!(attach(&pools, &u, &sink, list.clone()).await.unwrap(), (list.len(), None));
    for (x, l) in rec["pools"].as_array().unwrap().iter().zip(&list) {
        u.reg.put(entry(x, l));
    }
    // Пул другой DEX: его смена вида соседа не касается.
    let mut other = route_common::base("pancakeswap_v2", Some(2500), route_common::WBNB_USDT_V2, list[0].token0, list[0].token1);
    other.pool.venue = arb::core::types::VenueId("eth_dex".into());
    let kept = other.pool.reference.clone();
    u.reg.put(other);
    let first = PoolRef::Contract(list[0].address);
    u.checks.update_pool(&first, |f| f.gas_buy = Some(120_000));

    let old = tasks(&sink);
    assert!(!old.is_empty() && universe_rekind::changed(&p.ctx, &sink).is_empty());
    assert!(universe_rekind::run(&pools, &u, &sink).await.unwrap().is_empty());
    assert!(old.iter().all(|t| !t.is_finished()), "вид прежний — пачки работают");

    // Выключенная DEX: вид не известен, пулы не трогаются.
    set(&p, "dex.pool_enabled", json!(false)).await;
    set(&p, "dex.kind", json!("v2_fork_executor")).await;
    assert!(universe_rekind::changed(&p.ctx, &sink).is_empty());

    set(&p, "dex.pool_enabled", json!(true)).await;
    let now = families::classify(&p.ctx, DEX).unwrap();
    assert_eq!(universe_rekind::changed(&p.ctx, &sink).into_iter().collect::<Vec<_>>(), [DEX]);
    assert!(universe_rekind::run(&pools, &u, &sink).await.unwrap().is_empty());
    assert!(old.iter().all(AbortHandle::is_finished), "прежние пачки погашены");
    assert!(!tasks(&sink).is_empty() && tasks(&sink).iter().all(|t| !t.is_finished()), "новые пачки работают");
    assert_eq!(sink.known.lock().unwrap().len(), list.len(), "все пулы подключены снова");
    assert!(universe_rekind::changed(&p.ctx, &sink).is_empty(), "вид подключённых — новый");
    let left: Vec<PoolRef> = u.reg.snapshot().iter().filter(|e| !std::ptr::eq(e.family, now)).map(|e| e.pool.reference.clone()).collect();
    assert_eq!(left, [kept], "записей прежнего вида нет, чужая DEX на месте");
    assert_eq!(u.checks.pool(&first).gas_buy, None, "проба прежнего вида снята");
}
