//! Файл: venues/bsc_dex/pools/yield_basis_virtual.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — у роли virtual_pool к лесенке get_dy того же блока `at` читается
//! состояние для формулы VirtualPool (math/yb_virtual.rs): AMM — тем же чтением, что пул роли amm (pools/yield_basis.rs
//! read: get_state, price, fee; x0 сверяется с get_state), и Curve-пул залога — balances(0), balances(1), totalSupply
//! (+3 вызова в одном пакете). Сторона exact ⇔ формула совпала до wei со всеми точками лесенки этого чтения, годных
//! точек ≥ 2 (math/ladder_proof.rs; порог — quote/side_fit.rs min_units, допуск не задан — доказательства нет).
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Роль cryptopool (0) — pools/yield_basis_crypto.rs (поколения v2.1.0d и v3.0.0).
//! Перед сделкой те же вызовы едут попутчиком лесенки (pools/yield_basis_order.rs).
//! Кто вызывает: pools/yield_basis_quotes.rs (load), pools/yield_basis_order.rs.
//! От чего зависит: pools/yield_basis.rs (read, YieldBasisMarket), pools/balancer_v1.rs (data, views),
//! math/yb_virtual.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/yield_basis_virtual.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет).

use alloy_primitives::{Bytes, U256};
use serde_json::Value;

use crate::core::types::yield_basis::{LevState, Preview};
use crate::core::types::yield_basis_virtual::VirtualFacts;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::math::{ladder_proof, yb_virtual};
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::order_read::Ask;
use super::yield_basis::{self as y, YieldBasisMarket};

alloy::sol! {
    interface IYbPool {
        function balances(uint256 i) external view returns(uint256);
        function totalSupply() external view returns(uint256);
    }
}

/// Геттеры Curve-пула залога.
pub(super) fn pool_calls(m: YieldBasisMarket) -> [Ask; 3] {
    [
        data(m.cryptopool, IYbPool::balancesCall { i: U256::ZERO }),
        data(m.cryptopool, IYbPool::balancesCall { i: U256::ONE }),
        data(m.cryptopool, IYbPool::totalSupplyCall {}),
    ]
}

/// Состояние VirtualPool из AMM и ответов pool_calls. Ошибки: ABI.
pub(super) fn parse(amm: LevState, r: &[Bytes]) -> GatewayResult<VirtualFacts> {
    Ok(VirtualFacts {
        amm,
        stables: call::decode::<IYbPool::balancesCall>(&r[0])?,
        cryptos: call::decode::<IYbPool::balancesCall>(&r[1])?,
        supply: call::decode::<IYbPool::totalSupplyCall>(&r[2])?,
    })
}

/// Состояние VirtualPool на `at`. Ошибки: узел, ABI, сверка AMM (pools/yield_basis.rs read).
async fn facts(ctx: &Ctx, m: YieldBasisMarket, at: &Value) -> GatewayResult<VirtualFacts> {
    let calls = pool_calls(m);
    let (amm, r) = tokio::try_join!(y::read(ctx, m.lev(), at), views(ctx, &calls, at))?;
    parse(amm, &r)
}

/// Доказанность сторон по состоянию (чистая). Принимает: превью с точками, состояние, порог годной точки.
/// Возвращает: exact по сторонам coins. Ошибок нет.
pub fn exact(p: &Preview, v: &VirtualFacts, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&p.levels[side], min_out, |x| yb_virtual::out(v, side, x)))
}

/// Превью роли virtual_pool — с состоянием и доказательством; иные роли и отказ чтения — как есть. Ошибок нет.
pub(super) async fn attach(ctx: &Ctx, m: YieldBasisMarket, at: &Value, p: Preview) -> Preview {
    if m.role == 0 {
        // Решение 581 (этап 2): cryptopool — своя формула (pools/yield_basis_crypto.rs).
        return super::yield_basis_crypto::attach(ctx, m, at, p).await;
    }
    if m.role != 2 {
        return p;
    }
    let Ok(v) = facts(ctx, m, at).await else {
        return p;
    };
    with(ctx, p, v)
}

/// Превью с состоянием и доказательством VirtualPool. Ошибок нет.
pub(super) fn with(ctx: &Ctx, mut p: Preview, v: VirtualFacts) -> Preview {
    if let Ok(min_out) = super::super::quote::side_fit::min_units(ctx) {
        p.exact = exact(&p, &v, min_out);
    }
    p.virtual_pool = Some(Box::new(v));
    p
}
