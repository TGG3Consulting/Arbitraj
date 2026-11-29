//! Файл: venues/bsc_dex/math/next_block.rs
//! Что делает: возможные времена (целые секунды Unix, поле timestamp заголовка) СЛЕДУЮЩЕГО блока после блока чтения
//! по интервалу блока сети. Время блока в EVM — целые секунды, поэтому при интервале I мс следующий блок получает
//! время t + ⌊I/1000⌋ … t + ⌈I/1000⌉ (не меньше +1, если I ≥ 1000; при I < 1000 возможны и та же секунда, и +1 с).
//! Расчёты пулов, зависящие от времени блока сделки (TWAMM Ekubo и Fraxswap, комиссия Algebra V1 по оракулу,
//! MEVCapture Ekubo, проверка оракула Fluid), перебирают эти времена и берут худший для нас вариант.
//! Кто вызывает: ctx_block.rs (из настройки), quote/ekubo_trade_state.rs, quote/pool_quote.rs, pools/fusion_fee.rs,
//! pools/fusion_oracle.rs, pools/fusion_head.rs, pools/fraxswap.rs; тесты.
//! От чего зависит: ничего.
//! Настройки: нет (интервал — dex.block_interval_ms, читает ctx_block.rs).
//!
//! Записи: BSC — два блока в секунду (запись t237, math/fee_algebra_v1.rs next_block_fee); Base — 431 999 блоков за
//! 86 399 с (tests/data/first_run_dex_2026-11-26/baibai_volume_base.json: блоки 61 830 757 … 62 262 756) и шаги
//! timestamp 0 и 1 с между соседними блоками (synth_oracle_base.json.gz, headers); Ethereum — слоты по 12 с
//! (https://ethereum.org/developers/docs/blocks/#block-time).

use std::ops::RangeInclusive;

/// Миллисекунд в секунде — единица перевода, не параметр.
const MS: u64 = 1000;

/// Возможные сдвиги времени следующего блока от времени блока чтения, целые секунды: min_s ≤ сдвиг ≤ max_s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextBlock {
    pub min_s: u32,
    pub max_s: u32,
}

impl NextBlock {
    /// BSC без заданного интервала — прежнее поведение: следующий блок в ту же секунду или на секунду позже (запись
    /// t237: два блока в секунду). Используют ctx_block.rs (площадка bsc_dex без dex.block_interval_ms) и тесты на
    /// записях BSC.
    pub const BSC: NextBlock = NextBlock { min_s: 0, max_s: 1 };

    /// Из интервала блока сети. Принимает: интервал, миллисекунды (> 0). Возвращает: сдвиги; None — 0 или сдвиг не
    /// помещается в u32. Ошибок нет.
    pub fn from_ms(ms: u64) -> Option<Self> {
        if ms == 0 {
            return None;
        }
        let min_s = u32::try_from(ms / MS).ok()?;
        let max_s = u32::try_from(ms.div_ceil(MS)).ok()?;
        Some(Self { min_s, max_s })
    }

    /// Следующий блок может прийти в ту же секунду, что и блок чтения (интервал меньше секунды). Ошибок нет.
    pub fn same_second(&self) -> bool {
        self.min_s == 0
    }

    /// Время следующего блока известно однозначно (интервал кратен секунде). Ошибок нет.
    pub fn unique(&self) -> bool {
        self.min_s == self.max_s
    }

    /// Все возможные сдвиги, секунды. Ошибок нет.
    pub fn deltas(&self) -> RangeInclusive<u32> {
        self.min_s..=self.max_s
    }

    /// Текст для причин отказа: «+0 … +1 с» или «+12 с». Ошибок нет.
    pub fn text(&self) -> String {
        if self.unique() {
            format!("+{} с", self.max_s)
        } else {
            format!("+{} … +{} с", self.min_s, self.max_s)
        }
    }
}
