//! Файл: tests/v2_fee_router_560/sums.rs
//! Что делает: решение 560 — правило «подходит ли пул» (pools/v2_router_fee.rs allowed): источник fixed и вид v2_fork —
//! да; источник pool, источник не задан, вид без своего роутера (v2_fork_executor) — нет. Настройка dex.quoter_virtual
//! = да у вида V2 ничего не меняет: виртуальный квотер вид V2 не поддерживает (quote/virtual_quoter.rs supports),
//! квотером остаётся роутер — да. Суммы доказательства — следующим шагом, вместе с check/quoter_fee_sums.rs.
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod sums).
//! От чего зависит: arb::venues::bsc_dex::{pools::v2_router_fee, quote::virtual_quoter}, arb::settings,
//! tests/v2_fee_router_560 (запись).

use serde_json::{Value, json};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::v2_router_fee::{Source, allowed, source};
use arb::venues::bsc_dex::quote::virtual_quoter;

use super::{DEX, ctx, entry, fixture};

/// Задаёт или очищает настройку в области. Ошибок нет.
async fn set(c: &Ctx, name: &str, scope: Scope, v: Option<Value>) {
    c.settings.set(name, scope, v, "тест").await.unwrap();
}

#[tokio::test]
async fn allowed_only_plain_pair_with_router_and_fixed_source() {
    let f = fixture();
    let c = ctx("v2fee560-allowed", &f).await;
    let dex = Scope::Dex(DEX.into());
    let pair = entry(&f.pairs[0], "v2_fork", f.block);
    // Источник не задан — нет (и «не читается» — не fixed).
    assert_eq!(source(&c, pair.family), Source::Unknown);
    assert!(!allowed(&c, &pair));
    // Источник fixed и вид v2_fork — да.
    set(&c, "dex.v2_fee_source", dex.clone(), Some(json!("fixed"))).await;
    assert_eq!(source(&c, pair.family), Source::Fixed);
    assert!(allowed(&c, &pair));
    // Вид без своего роутера (сверяется обменом через исполнитель, решение 280) — нет.
    assert!(!allowed(&c, &entry(&f.pairs[0], "v2_fork_executor", f.block)));
    // Запись с иным состоянием (не два резерва пары V2; здесь — состояние пула Uniswap V3 записи 2026-10-25) — нет.
    let mut odd = pair.clone();
    odd.pool.state = crate::depth_common::aave_v3(&crate::depth_common::rec())
        .0
        .pool
        .state;
    assert!(!allowed(&c, &odd));
    // dex.quoter_virtual = да: вид V2 виртуальный квотер не поддерживает — квотером остаётся роутер, пул подходит.
    set(&c, "dex.quoter_virtual", dex.clone(), Some(json!(true))).await;
    assert!(!virtual_quoter::on(&c, DEX, pair.family.proto));
    assert!(allowed(&c, &pair));
    // Источник pool — нет.
    set(&c, "dex.v2_fee_source", dex, Some(json!("pool"))).await;
    assert_eq!(source(&c, pair.family), Source::Own);
    assert!(!allowed(&c, &pair));
}
