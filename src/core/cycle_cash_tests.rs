//! Файл: core/cycle_cash_tests.rs
//! Что делает: решение 616 (580-Н10) — общая касса держателя (пары RouterLedger) у нескольких кошельков DEX ↔ DEX: правило
//! занятости core/cycle_wallets.rs pools_of. Ядро и сделка — как в dexdex_flash_tests.rs.
//! Кто вызывает: cargo test (модуль подключён в core/mod.rs).
//! От чего зависит: core/{cycle_wallets, dexdex_flash_tests}.rs.

use alloy_primitives::Address;

use super::cycle_wallets::{POOL_BUSY, Skip, claim, pick_for, pools_of};
use super::dexdex_flash_tests::{core, cycle_of, dos, two};
use crate::core::types::{DexCycleHop, PoolKind, PoolRef};

/// Решение 616 (580-Н10): разные пары одной кассы держателя с одной монетой выплаты — второй круг пропускается, пока
/// первый в полёте; другая монета выплаты или пул со своими деньгами не ждут. Адреса пулов и кассы условные: правило смотрит
/// только на совпадение.
#[tokio::test]
async fn shared_cash_is_one_resource_for_wallets() {
    let core = core("cash616").await;
    let v = two(&core).await;
    let list = super::cycle_wallets::list(&core, &v);
    let base = cycle_of(&dos());
    let holder = Address::repeat_byte(0xca);
    let circle = |pool: u8, cash_from, token_out| {
        let mut c = base.clone();
        c.flash = None;
        c.hops = vec![DexCycleHop {
            index: 1,
            family: "sashimiswap".into(),
            kind: PoolKind::V2,
            pool: PoolRef::Contract(Address::repeat_byte(pool)),
            token_in: base.base,
            token_out,
            fee_pct: Default::default(),
            hook_pct: Default::default(),
            gas_units: 0,
            cash_from,
        }];
        c
    };
    let (x, y) = (base.base, holder);
    let first = claim(&core, &v, "w1", pools_of(&circle(1, Some(holder), x)), "цикл").unwrap();
    match pick_for(&core, &v, &circle(2, Some(holder), x), &list) {
        Err(Skip::Next(why)) => assert_eq!(why, POOL_BUSY),
        _ => panic!("та же касса и монета — ждёт"),
    }
    for c in [circle(2, Some(holder), y), circle(2, None, x)] {
        assert_eq!(pick_for(&core, &v, &c, &list).ok().map(|w| w.0), Some("w2".to_string()));
    }
    drop(first);
    let free = pick_for(&core, &v, &circle(2, Some(holder), x), &list);
    assert_eq!(free.ok().map(|w| w.0), Some("w1".to_string()));
}
