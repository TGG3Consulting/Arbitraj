//! Файл: venues/bsc_dex/pools/llamma_formula.rs
//! Что делает: решение 581 (этап 2, LLAMMA) — к лесенке AMM на блоке `at` (pools/llamma_quotes.rs load):
//! - поколение — по коду контракта (тот же eth_getCode, что сверка класса pools/llamma.rs): только сборки v1
//!   (math/llamma_v1.rs tail); иной класс — формулы нет;
//! - одна пачка JSON-RPC: 10 слотов хранилища по раскладке v1 (eth_getStorageAt) и price() оракула из хвоста кода,
//!   время блока — заголовок `at` (pools/nami_fee.rs timestamp);
//! - полосы окна active_band ± MAX_TICKS (∩ [min_band, max_band]) — геттеры bands_x / bands_y одним multicall;
//! - сторона exact ⇔ get_dxdy формулой (math/llamma_swap.rs) совпал до wei со всеми точками этого чтения, годных
//!   точек ≥ 2 (math/ladder_proof.rs; порог — quote/side_fit.rs min_units, допуск не задан — доказательства нет).
//!
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Нагрузка: +12 запросов в пачке и +1 eth_call (multicall до 202 геттеров) на чтение лесенки AMM v1.
//! Кто вызывает: pools/llamma_quotes.rs (load).
//! От чего зависит: pools/nami_batch.rs, pools/nami_fee.rs, pools/balancer_v1.rs (data, views), math/llamma_v1.rs,
//! math/llamma_swap.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/llamma.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет полос).

use alloy_primitives::{B256, U256};
use serde_json::{Value, json};

use crate::core::types::llamma::{Formula, State};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::{ladder_proof, llamma_swap, llamma_v1};
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::nami_batch as batch;

alloy::sol! {
    interface ILlammaV1 {
        function price() external view returns (uint256);
        function bands_x(int256 n) external view returns (uint256);
        function bands_y(int256 n) external view returns (uint256);
    }
}

/// Номер полосы в int256 ABI.
fn int(n: i64) -> alloy_primitives::I256 {
    alloy_primitives::I256::try_from(n).unwrap_or_default()
}

/// Чтения формулы на `at`. Ошибки: класс не v1, узел, ABI, окно.
async fn read(c: &Ctx, s: &State, code: &[u8], at: &Value) -> GatewayResult<Formula> {
    let bad = || c.err(ErrorCode::NotApplicable, "LLAMMA 581: класс кода или окно полос без формулы");
    let tail = llamma_v1::tail(code).ok_or_else(bad)?;
    let slot = |n: u64| ("eth_getStorageAt", json!([s.amm, B256::from(U256::from(n)), at]));
    let reqs = [
        slot(llamma_v1::SLOTS[0]),
        slot(llamma_v1::SLOTS[1]),
        slot(llamma_v1::SLOTS[2]),
        slot(llamma_v1::SLOTS[3]),
        slot(llamma_v1::SLOTS[4]),
        slot(llamma_v1::SLOTS[5]),
        slot(llamma_v1::SLOTS[6]),
        slot(llamma_v1::SLOTS[7]),
        slot(llamma_v1::SLOTS[8]),
        slot(llamma_v1::SLOTS[9]),
        batch::view(at, llamma_v1::oracle(tail), ILlammaV1::priceCall {}),
    ];
    let (rows, timestamp) = tokio::try_join!(batch::read(c, reqs), super::nami_fee::timestamp(c, at))?;
    let mut slots = [U256::ZERO; 10];
    for (v, raw) in slots.iter_mut().zip(&rows) {
        *v = U256::try_from_be_slice(raw).ok_or_else(bad)?;
    }
    let price = batch::decode(&rows[10], ILlammaV1::priceCall {})?;
    let (lo, hi) = llamma_v1::window(&slots).ok_or_else(bad)?;
    let calls: Vec<_> = (lo..=hi)
        .flat_map(|n| {
            [
                data(s.amm, ILlammaV1::bands_xCall { n: int(n) }),
                data(s.amm, ILlammaV1::bands_yCall { n: int(n) }),
            ]
        })
        .collect();
    let r = views(c, &calls, at).await?;
    let mut bands = Vec::with_capacity(r.len() / 2);
    for pair in r.chunks(2) {
        let [x, y] = pair else { return Err(bad()) };
        bands.push([call::decode::<ILlammaV1::bands_xCall>(x)?, call::decode::<ILlammaV1::bands_yCall>(y)?]);
    }
    llamma_v1::build(code, &slots, price, timestamp, bands).ok_or_else(bad)
}

/// Доказанность сторон (чистая): сторона 0 — вход coins(0). Ошибок нет.
pub fn exact(s: &State, f: &Formula, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&s.levels[side], min_out, |x| llamma_swap::get_dy(f, side, x)))
}

/// Состояние с формулой и доказательством; класс без формулы или отказ чтения — как есть. Ошибок нет.
pub(super) async fn proved(c: &Ctx, at: &Value, code: &[u8], mut s: State) -> State {
    let Ok(f) = read(c, &s, code, at).await else {
        return s;
    };
    if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
        s.exact = exact(&s, &f, min_out);
    }
    s.formula = Some(f);
    s
}
