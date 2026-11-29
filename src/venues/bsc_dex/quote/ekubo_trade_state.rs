//! Файл: venues/bsc_dex/quote/ekubo_trade_state.rs
//! Что делает: состояние пула Ekubo «к блоку сделки» (решение 454). У пула без TWAMM — прочитанное (событиями ведётся
//! точно). У пула с TWAMM ядро перед нашим обменом исполняет виртуальные ордера до времени блока сделки
//! (TWAMM.beforeSwap), а время блока сделки заранее неизвестно: берутся все возможные времена следующего блока —
//! t + сдвиг, t = max(время блока чтения, время нашего сервера, секунды), сдвиги — по интервалу блока сети площадки
//! (ctx_block.rs, math/next_block.rs: BSC — 0 и +1 с, Base при интервале меньше секунды — так же, Ethereum — +12 с);
//! расчёт — по худшему (тот же приём, что у MEVCapture решения 447). Сравнение времени блока с часами сервера — как у
//! проверки возраста головы (node/head_age.rs, решение 259).
//! Кто вызывает: quote/pool_quote.rs, quote/depth_band.rs (ветка Ekubo).
//! От чего зависит: core/types (EkuboData), math/ekubo_virtual.rs, math/next_block.rs, chrono.
//! Настройки: нет (интервал блока — dex.block_interval_ms, читает вызывающий через Ctx::next_block; горизонт
//! прочитанного — dex.ekubo_twamm_horizon_s, задаёт чтение пула).
//!
//! Источник — EkuboProtocol/evm-contracts@61d09daa src/extensions/TWAMM.sol L655-L657 (beforeSwap), L394-L600
//! (исполнение до block.timestamp).

use crate::core::types::EkuboData;

use super::super::math::ekubo_virtual::advance;
use super::super::math::next_block::NextBlock;

/// Состояния пула к возможным временам блока сделки, по возрастанию времени. Принимает: прочитанное состояние;
/// `next` — возможные сдвиги следующего блока (вызывается только у пула с TWAMM). Возвращает: одно (без TWAMM) или
/// по одному на каждое возможное время. Ошибки (текст): интервал блока сети не задан (причина от `next`), время
/// сделки за прочитанным горизонтом TWAMM или расчёт виртуальных ордеров откатился бы.
pub fn at_trade(
    d: &EkuboData,
    next: impl FnOnce() -> Result<NextBlock, String>,
) -> Result<Vec<EkuboData>, String> {
    if d.twamm.is_none() {
        return Ok(vec![d.clone()]);
    }
    let nb = next()?;
    let secs = chrono::Utc::now().timestamp();
    let now = u64::try_from(secs).unwrap_or_default();
    let t = d.block_ts.max(now);
    let mut out = Vec::with_capacity(nb.deltas().count());
    for k in nb.deltas() {
        let at = t + u64::from(k);
        let s = advance(d, at).ok_or_else(|| {
            format!(
                "TWAMM: виртуальные ордера к времени {at} (блок сделки {}) не считаются — время за \
                 прочитанным горизонтом (dex.ekubo_twamm_horizon_s) или расчёт откатился бы; \
                 пул нужно перечитать",
                nb.text()
            )
        })?;
        out.push(s);
    }
    Ok(out)
}
