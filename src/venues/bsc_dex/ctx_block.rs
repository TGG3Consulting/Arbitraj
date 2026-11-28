//! Файл: venues/bsc_dex/ctx_block.rs
//! Что делает: интервал блока сети площадки DEX (dex.block_interval_ms) → возможные времена следующего блока
//! (math/next_block.rs NextBlock). Одна настройка площадки на все расчёты, зависящие от времени блока сделки: TWAMM
//! Ekubo и Fraxswap, комиссия Algebra V1 по оракулу (THENA Fusion и др. вида Proto::Algebra), MEVCapture Ekubo,
//! проверка оракула Fluid.
//! Не задана: у площадки bsc_dex — прежнее поведение (та же секунда или +1 с, NextBlock::BSC); у площадок других
//! сетей — NotConfigured с именем настройки (время блока Base, Ethereum, Arbitrum другое, расчёт по BSC был бы неверен).
//! Кто вызывает: quote/pool_quote.rs (Ekubo, Fluid), quote/depth_band.rs (через вызывающих), pools/fusion_fee.rs,
//! pools/fusion_head.rs, pools/fraxswap.rs.
//! От чего зависит: ctx.rs, ctx_place.rs (BSC_ID), math/next_block.rs.
//! Настройки: dex.block_interval_ms [площадка DEX] (docs/SETTINGS.md, docs/SETTINGS_CASES.md).

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::ctx::Ctx;
use super::ctx_place::BSC_ID;
use super::math::next_block::NextBlock;

/// Имя настройки интервала блока сети.
pub const BLOCK_INTERVAL: &str = "dex.block_interval_ms";

impl Ctx {
    /// Возможные сдвиги времени следующего блока (см. шапку). Принимает: окружение. Возвращает: NextBlock.
    /// Ошибки: NotConfigured — не задана у площадки не bsc_dex (с именем настройки и причиной), 0 или слишком велика;
    /// Internal — значение не целое.
    pub fn next_block(&self) -> GatewayResult<NextBlock> {
        let ms = match self.int(BLOCK_INTERVAL) {
            Ok(v) => v,
            Err(e) if e.code == ErrorCode::NotConfigured && self.place.id == BSC_ID => {
                return Ok(NextBlock::BSC);
            }
            Err(e) if e.code == ErrorCode::NotConfigured => {
                return Err(self.not_set(
                    BLOCK_INTERVAL,
                    format!(
                        "не задан интервал блока сети площадки {} ({BLOCK_INTERVAL}): время блока сделки для TWAMM, \
                         комиссии Algebra по оракулу, MEVCapture и оракула Fluid не считается",
                        self.place.id
                    ),
                ));
            }
            Err(e) => return Err(e),
        };
        NextBlock::from_ms(ms).ok_or_else(|| {
            self.not_set(
                BLOCK_INTERVAL,
                format!("{BLOCK_INTERVAL} = {ms}: нужно целое больше 0 (миллисекунды)"),
            )
        })
    }
}
