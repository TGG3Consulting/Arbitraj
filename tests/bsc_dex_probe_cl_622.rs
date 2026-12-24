//! Файл: tests/bsc_dex_probe_cl_622.rs
//! Что делает: решение 622 (К22) — пробный круг мелкого пула CL без крючка с постоянной комиссией считается на состоянии
//! ПОСЛЕ покупки (quote/cl_after.rs), поэтому пул с одними монетами больше не отсеивается до пробы налогов.
//! На живой записи Ethereum 24.12.2026 (tests/data/cl_one_side_622): состояние после обмена сверено с самим контрактом —
//! V4Quoter провёл USDC → монета → USDC через один пул, числа совпадают до единицы. Пул с одним USDC, пул с крючком и
//! динамическая комиссия не проходят, как раньше.
//! Кто вызывает: cargo test. От чего зависит: tests/{native_common, depth_common}. Моков нет.

mod depth_common;
mod native_common;

use std::collections::BTreeMap;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, U256, hex};
use serde_json::Value;

use arb::core::types::{PoolRef, PoolState};
use arb::venues::bsc_dex::pools::abi_v4::IStateView;
use arb::venues::bsc_dex::pools::key::PoolKey;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::ticks::{TickData, TickMap};
use arb::venues::bsc_dex::quote::{cl_after, pool_quote, side_fit};

/// 20 USDC — сумма, на которой записан квотер.
const CAP: u64 = 20_000_000;
/// ⌈100 / 0,11⌉ — наименьший выход при допуске квотера 0,11 % (как в tests/bsc_dex_probe_shallow_t178.rs).
const MIN: u64 = 910;

struct Rec(Value);

impl Rec {
    fn load() -> Self {
        let text = std::fs::read_to_string("tests/data/cl_one_side_622/raw_rpc.json").unwrap();
        Self(serde_json::from_str(&text).unwrap())
    }

    /// Ответ узла по имени вызова; None — откат.
    fn raw(&self, name: &str) -> Option<Vec<u8>> {
        let calls = self.0["calls"].as_array().unwrap();
        let c = calls.iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("нет «{name}»"));
        c["result"].as_str().map(|s| hex::decode(s).unwrap())
    }

    /// Выход квотера (первое слово).
    fn out(&self, name: &str) -> Option<U256> {
        self.raw(name).map(|b| U256::from_be_slice(&b[..32]))
    }

    /// Пул записи номер `i` как запись реестра бота: монета — токен0, встречный — USDC (токен1).
    fn entry(&self, i: usize) -> (String, Entry) {
        let p = &self.0["pools"][i];
        let id = p["id"].as_str().unwrap().to_string();
        let key = PoolKey::read(&self.raw(&format!("{id} poolKeys")).unwrap()).unwrap();
        assert_eq!(key.id(), id.parse::<B256>().unwrap(), "ключ — этого пула");
        let PoolKey::Uniswap(k) = &key else { panic!("ключ не Uniswap V4") };
        let s = self.raw(&format!("{id} getSlot0")).unwrap();
        let s = IStateView::getSlot0Call::abi_decode_returns(&s).unwrap();
        let l = self.raw(&format!("{id} getLiquidity")).unwrap();
        let prefix = format!("{id} getTickLiquidity ");
        let mut ticks = BTreeMap::new();
        for c in self.0["calls"].as_array().unwrap() {
            let Some(t) = c["name"].as_str().unwrap().strip_prefix(&prefix) else { continue };
            let b = hex::decode(c["result"].as_str().unwrap()).unwrap();
            let x = IStateView::getTickLiquidityCall::abi_decode_returns(&b).unwrap();
            ticks.insert(t.parse().unwrap(), TickData { gross: x.liquidityGross, net: x.liquidityNet });
        }
        let mut e = native_common::entry("uniswap_v4", None);
        let spacing = k.tick_spacing.as_i32();
        (e.pool.token0, e.pool.token1) = (k.currency0, k.currency1);
        (e.coin, e.usdt) = (k.currency0, k.currency1);
        e.pool.reference = PoolRef::Singleton { manager: Address::ZERO, id: key.id() };
        (e.pool.tick_spacing, e.pool.fee_pips) = (Some(spacing), Some(k.fee));
        e.pool.state = PoolState::Cl {
            sqrt_price_x96: s.sqrtPriceX96.to(),
            tick: s.tick.as_i32(),
            liquidity: IStateView::getLiquidityCall::abi_decode_returns(&l).unwrap(),
            protocol_fee: s.protocolFee.to(),
            lp_fee: s.lpFee.to(),
        };
        let w = |k: usize| p["words"][k].as_i64().unwrap() as i16;
        e.ticks = Some(TickMap { spacing, ticks: ticks.into(), words: (w(0), w(1)) });
        e.key = Some(key);
        (id, e)
    }
}

#[tokio::test]
async fn coin_only_pools_pass_and_match_the_contract() {
    let ctx = native_common::ctx("622-cl").await;
    let r = Rec::load();
    let (cap, min) = (U256::from(CAP), U256::from(MIN));
    for i in 0..3 {
        let (id, e) = r.entry(i);
        let bought = r.out(&format!("{id} quote buy {CAP}")).unwrap();
        // До решения 622 (состояние до покупки — так считается пул без ключа) круг не проходил: продать нечем.
        let old = Entry { key: None, ..e.clone() };
        assert_eq!(side_fit::round_trip(&ctx, &old, cap, min), None, "{id}");
        let t = side_fit::round_trip(&ctx, &e, cap, min).unwrap_or_else(|| panic!("{id}: круг не проходит"));
        assert_eq!((t.amount, t.coins), (cap, bought), "{id}");
        // Состояние после покупки — как у контракта: продажа всего купленного даёт ту же сумму до единицы.
        let mut x = e.clone();
        x.pool.state = cl_after::state(&e, e.usdt, cap).unwrap();
        let back = pool_quote::swap(&ctx, &x, e.coin, true, bought).unwrap();
        assert!(back.complete, "{id}");
        assert_eq!(Some(back.amount_out), r.out(&format!("{id} quote round {CAP}")), "{id}");
    }
}

#[tokio::test]
async fn wrong_pools_still_do_not_pass() {
    let ctx = native_common::ctx("622-cl-no").await;
    let r = Rec::load();
    let (cap, min) = (U256::from(CAP), U256::from(MIN));
    // В пуле только USDC: контракт покупку откатил — и круг не проходит.
    let (id, e) = r.entry(3);
    assert_eq!(r.out(&format!("{id} quote buy {CAP}")), None);
    assert_eq!(side_fit::round_trip(&ctx, &e, cap, min), None);
    // Тот же годный пул, но с крючком, с динамической комиссией или с другой комиссией в состоянии — расчёта «после» нет.
    let (_, good) = r.entry(0);
    let spoil: [fn(&mut Entry); 3] = [
        |e| if let Some(PoolKey::Uniswap(k)) = &mut e.key { k.hooks = Address::repeat_byte(1) },
        |e| if let Some(PoolKey::Uniswap(k)) = &mut e.key { k.fee = 0x80_0000 },
        |e| if let PoolState::Cl { lp_fee, .. } = &mut e.pool.state { *lp_fee += 1 },
    ];
    for f in spoil {
        let mut e = good.clone();
        f(&mut e);
        assert_eq!(cl_after::state(&e, e.usdt, cap), None);
        assert_eq!(side_fit::round_trip(&ctx, &e, cap, min), None);
    }
}

/// Живой пул с крючком: OPN Infinity CL 0x3ce99c11… (tests/data/depth_2026-10-25) — ключ с крючком, круг не проходит.
#[tokio::test]
async fn recorded_hook_pool_does_not_pass() {
    let ctx = native_common::ctx("622-cl-hook").await;
    let r = depth_common::rec();
    // У пулов V2/V3 в записи id = null.
    let is = |p: &&Value| p["id"].as_str().is_some_and(|x| x.starts_with("0x3ce99c11"));
    let p = r.pools.iter().find(is).unwrap();
    let mut e = depth_common::cl_entry(&r, p).unwrap();
    let key = &r.got[&format!("{} CLPoolManager poolIdToPoolKey", p["tag"].as_str().unwrap())];
    let key = PoolKey::read(key).unwrap();
    assert!(!key.hooks().is_zero());
    e.key = Some(key);
    let cap = U256::from(20u64) * U256::from(10u64).pow(U256::from(18u8));
    assert_eq!(cl_after::state(&e, e.usdt, cap), None);
    assert_eq!(side_fit::round_trip(&ctx, &e, cap, U256::from(MIN)), None);
}
