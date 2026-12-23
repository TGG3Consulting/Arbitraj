//! Measured swap levels of a Curve lending AMM. Each point records money actually exchanged.
//! LLAMMA.get_dxdy can consume less than the offered input at its last reachable band.
//! https://docs.curve.finance/developer/integration/llamma/
use super::LadderPoint;
use alloy_primitives::{Address, B256, U256};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub factory: Address,
    pub index: u64,
    pub amm: Address,
    pub runtime: B256,
    pub controller: Address,
    pub coins: [Address; 2],
    pub levels: [Vec<LadderPoint>; 2],
    /// Largest offered amount for which a partial debit was physically quoted.
    pub partial_cap: [Option<U256>; 2],
    /// Решение 581 (этап 2): состояние AMM v1 на блоке чтения лесенки — для calc_swap_out (math/llamma_swap.rs);
    /// None — класс кода без формулы или отказ чтения (лесенка).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::shared_arc")]
    pub formula: Option<std::sync::Arc<Formula>>,
    /// Решение 581: сторона доказана — формула совпала до wei со всеми точками этого чтения; иначе хорда.
    #[serde(default)]
    pub exact: [bool; 2],
    /// Решение 581 (П1): сколько первых точек стороны вошло в доказательство — формула котирует не дальше последней из них.
    #[serde(default)]
    pub proven: [usize; 2],
}
/// Решение 581 (этап 2): математика класса сборки LLAMMA (math/llamma_v1.rs CLASSES).
/// V1 — vyper 0.3.10 (комиссия полосы get_dynamic_fee); Old — 0.3.7 / 0.3.9 (комиссия max(fee, p_o[1]) на весь обмен,
/// limit_p_o без предела, checked в _get_y0; additive — _rate_mul сложением, floor — assert exp_result > 1000);
/// V2 — vyper 0.4.3 (как V1, exp — snekmate _wad_exp).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Math {
    V1,
    Old { additive: bool, floor: bool },
    V2,
}
/// Решение 581 (этап 2): чтения LLAMMA одного блока (math/llamma_v1.rs build): слоты хранилища по раскладке класса,
/// price() оракула, время блока, неизменяемые из хвоста кода и полосы окна active_band ± MAX_TICKS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Formula {
    pub math: Math,
    pub timestamp: u64,
    pub price: U256,
    pub fee: U256,
    pub rate: U256,
    pub rate_time: U256,
    pub rate_mul: U256,
    /// active_band, min_band, max_band.
    pub bands_at: [i64; 3],
    pub old_p_o: U256,
    pub old_dfee: U256,
    pub prev_p_o_time: U256,
    /// BORROWED_PRECISION, COLLATERAL_PRECISION.
    pub precisions: [U256; 2],
    pub base_price: U256,
    pub a: U256,
    /// LOG_A_RATIO — int256 в доп. коде.
    pub log_a_ratio: U256,
    pub max_oracle_dn_pow: U256,
    /// Номер первой полосы окна; bands — [bands_x, bands_y] подряд от неё.
    pub first_band: i64,
    pub bands: Vec<[U256; 2]>,
    /// Контракт price_oracle_contract() (решение 581, Б1); состояние старого вида — 0.
    #[serde(default)]
    pub oracle: Address,
    /// Чтение перед сделкой: готовые значения геттеров вместо слотов; None — фоновое чтение (слоты).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<Ready>,
}
/// Решение 581 (Б1): геттеры AMM того же блока — [price_oracle(), доля динамической комиссии] и get_base_price().
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub p_o: [U256; 2],
    pub base_price: U256,
}
impl State {
    pub fn side(&self, input: Address) -> Option<usize> {
        self.coins.iter().position(|&a| a == input)
    }
    pub fn points(&self, input: Address) -> Option<&[LadderPoint]> {
        Some(&self.levels[self.side(input)?])
    }
}
