//! Файл: venues/bsc_dex/pools/llamma_formula.rs
//! Что делает: решение 581 (этап 2, LLAMMA) — к лесенке AMM на блоке `at` (pools/llamma_quotes.rs load):
//! - класс сборки — по коду контракта (тот же eth_getCode, что сверка класса pools/llamma.rs; math/llamma_v1.rs class):
//!   v1 0.3.10, 0.3.9, 0.3.7 (два класса), V2 0.4.3; иной код — формулы нет;
//! - одна пачка JSON-RPC: 10 слотов хранилища по раскладке класса (eth_getStorageAt) и слот оракула (0.3.7, V2);
//! - один multicall: price() оракула (адрес — хвост кода или слот) и полосы окна active_band ± MAX_TICKS
//!   (∩ [min_band, max_band]) геттерами bands_x / bands_y;
//! - время блока — из заголовка, по которому получен `at` (pools/load.rs, без отдельного запроса);
//! - сторона exact ⇔ формула совпала до wei со всеми точками этого чтения, годных точек ≥ 2 (math/ladder_proof.rs;
//!   порог — quote/side_fit.rs min_units). Точка неполного расхода (последняя, вход = потрачено; State.partial_cap —
//!   запрошенная сумма) сверяется так, как её получил бот: get_dxdy(partial_cap) = (вход, выход) точки; не совпала или
//!   partial_cap нет — точка в доказательство не входит (в лесенке остаётся), и формула котирует не дальше последней
//!   доказанной точки (State.proven, quote/llamma_quote.rs).
//!
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Нагрузка: +11 запросов в пачке и +1 eth_call (multicall до 203 вызовов) на фоновое чтение лесенки AMM; перед сделкой —
//! 0 (pools/llamma_order.rs).
//! Кто вызывает: pools/llamma_quotes.rs (load), pools/llamma_order.rs.
//! От чего зависит: pools/nami_batch.rs, pools/balancer_v1.rs (data, views), math/llamma_v1.rs, math/llamma_swap.rs,
//! math/ladder_proof.rs, quote/side_fit.rs, core/types/llamma.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет полос).

use std::sync::Arc;

use alloy_primitives::{B256, U256};
use serde_json::{Value, json};

use crate::core::types::LadderPoint;
use crate::core::types::llamma::{Formula, State};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::{ladder_proof, llamma_swap, llamma_v1};
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::nami_batch as batch;

alloy::sol! {
    /// Геттеры, кроме price() (контракт оракула), — самого AMM; у V2 нет dynamic_fee().
    interface ILlammaV1 {
        function price() external view returns (uint256);
        function price_oracle() external view returns (uint256);
        function price_oracle_contract() external view returns (address);
        function get_base_price() external view returns (uint256);
        function fee() external view returns (uint256);
        function dynamic_fee() external view returns (uint256);
        function active_band() external view returns (int256);
        function min_band() external view returns (int256);
        function max_band() external view returns (int256);
        function bands_x(int256 n) external view returns (uint256);
        function bands_y(int256 n) external view returns (uint256);
    }
}

/// Номер полосы в int256 ABI.
pub(super) fn int(n: i64) -> alloy_primitives::I256 {
    alloy_primitives::I256::try_from(n).unwrap_or_default()
}

/// Чтения формулы на `at`. Ошибки: класс без формулы, узел, ABI, окно.
async fn read(c: &Ctx, s: &State, code: &[u8], at: &Value, timestamp: u64) -> GatewayResult<Formula> {
    let bad = || c.err(ErrorCode::NotApplicable, "LLAMMA 581: класс кода или окно полос без формулы");
    let (class, tail) = llamma_v1::class(code).ok_or_else(bad)?;
    let slot = |n: u64| ("eth_getStorageAt", json!([s.amm, B256::from(U256::from(n)), at]));
    let k = class.slots;
    let oracle = class.oracle_slot.unwrap_or(k[0]);
    let reqs = [k[0], k[1], k[2], k[3], k[4], k[5], k[6], k[7], k[8], k[9], oracle].map(slot);
    let rows = batch::read(c, reqs).await?;
    let mut words = [U256::ZERO; 11];
    for (v, raw) in words.iter_mut().zip(&rows) {
        *v = U256::try_from_be_slice(raw).ok_or_else(bad)?;
    }
    let slots: [U256; 10] = words[..10].try_into().map_err(|_| bad())?;
    let oracle = llamma_v1::oracle(class, tail, Some(words[10])).ok_or_else(bad)?;
    let (lo, hi) = llamma_v1::window(&slots).ok_or_else(bad)?;
    let mut calls = vec![data(oracle, ILlammaV1::priceCall {})];
    for n in lo..=hi {
        calls.push(data(s.amm, ILlammaV1::bands_xCall { n: int(n) }));
        calls.push(data(s.amm, ILlammaV1::bands_yCall { n: int(n) }));
    }
    let r = views(c, &calls, at).await?;
    let price = call::decode::<ILlammaV1::priceCall>(r.first().ok_or_else(bad)?)?;
    let mut bands = Vec::with_capacity(r.len() / 2);
    for pair in r[1..].chunks(2) {
        let [x, y] = pair else { return Err(bad()) };
        bands.push([call::decode::<ILlammaV1::bands_xCall>(x)?, call::decode::<ILlammaV1::bands_yCall>(y)?]);
    }
    let f = llamma_v1::build(code, &slots, price, timestamp, bands).ok_or_else(bad)?;
    Ok(Formula { oracle, ..f })
}

/// Точки доказательства стороны: точка неполного расхода — только если get_dxdy(partial_cap) = её (вход, выход).
pub fn proof_points(levels: &[LadderPoint], cap: Option<U256>, f: &Formula, side: usize) -> Vec<LadderPoint> {
    let mut pts = levels.to_vec();
    if let Some(last) = pts.last().copied()
        && cap.is_some_and(|c| last.amount_in < c)
        && proof_out(cap, f, side, last.amount_in) != Some(last.amount_out)
    {
        pts.pop();
    }
    pts
}

/// Выход формулы для доказательства: полный расход — get_dy; точка неполного расхода — выход get_dxdy(partial_cap).
pub fn proof_out(cap: Option<U256>, f: &Formula, side: usize, x: U256) -> Option<U256> {
    if let Some(cap) = cap
        && let Some((used, out)) = llamma_swap::get_dxdy(f, side, cap)
        && used == x
        && used < cap
    {
        return Some(out);
    }
    llamma_swap::get_dy(f, side, x)
}

/// Доказанность сторон (чистая): сторона 0 — вход coins(0). Ошибок нет.
pub fn exact(s: &State, f: &Formula, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| {
        let cap = s.partial_cap[side];
        ladder_proof::proven(&proof_points(&s.levels[side], cap, f, side), min_out, |x| proof_out(cap, f, side, x))
    })
}

/// Состояние с формулой и доказательством; класс без формулы или отказ чтения — как есть. Ошибок нет.
pub(super) async fn proved(c: &Ctx, at: &Value, timestamp: u64, code: &[u8], mut s: State) -> State {
    let Ok(f) = read(c, &s, code, at, timestamp).await else {
        return s;
    };
    if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
        s.exact = exact(&s, &f, min_out);
        s.proven = [0, 1].map(|side| proof_points(&s.levels[side], s.partial_cap[side], &f, side).len());
    }
    s.formula = Some(Arc::new(f));
    s
}
