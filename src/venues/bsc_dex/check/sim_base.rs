//! Файл: venues/bsc_dex/check/sim_base.rs
//! Что делает: базовый блок eth_simulateV1 (check/simulate.rs) — номер и время симулированного блока
//! (blockOverrides.time). Решение 127: у ВСЕХ симуляций свопа перед отправкой (прямой и умный путь Universal Router,
//! бандл, исполнитель, цикл DEX ↔ DEX, сухие сделки) и у проб время симулированного блока = время головы + шаг сети
//! площадки, а не +12 с узла BSC; один источник — head() (та же голова, на которой идёт симуляция и от которой считан
//! срок). Аудит settle-node п. 5: шаг — из интервала блока сети площадки dex.block_interval_ms (ctx_block.rs
//! Ctx::next_block): ⌈I/1000⌉ с — наибольший возможный сдвиг времени следующего блока (NextBlock::max_s). Раньше зашито:
//! 12 с при chainId 1, иначе 1 с. bsc_dex без настройки — NextBlock::BSC, шаг 1 с (прежнее); Ethereum 12000 мс — 12 с;
//! Base 200 мс — 1 с; у площадки другой сети без настройки — NotConfigured (ctx_block.rs).
//! Кто вызывает: check/{simulate, probe, native_probe, service_tax, surge_probe}.rs, exec/{trade_direct, trade_smart,
//! bundle_send, bundle_trade, cycle_bundle_trade, cycle_dry, cycle_exec, dry_build, dry_build_once, presell_layout}.rs,
//! exec/executor/{sim, trade}.rs, clipper/*, quote/v2_wallet_sim.rs, pools/{antfarm_*, angstrom_ladder,
//! bundles_profile}.rs.
//! От чего зависит: node/heads.rs (номер и время головы), ctx_block.rs (Ctx::next_block).
//! Настройки: dex.block_interval_ms [площадка DEX] (через ctx_block.rs; узел — bsc.node_http_url; свежесть головы — feed.stale_after_ms,
//! feed.max_block_age_ms).

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::heads::Heads;

/// Что делает: шаг времени симулированного блока площадки, секунды — наибольший сдвиг времени следующего блока по
/// интервалу блока сети (Ctx::next_block().max_s). Смысл: блок, в который реально попадёт транзакция, не раньше этого
/// времени; BSC требует время строго больше базового (bsc 947ba1cb internal/ethapi/simulate.go#L584-L588) — у bsc_dex
/// без настройки шаг 1 с, как раньше. Принимает: окружение. Возвращает: секунды.
/// Ошибки: NotConfigured — dex.block_interval_ms не задана у площадки не bsc_dex (ctx_block.rs).
pub fn step(ctx: &Ctx) -> GatewayResult<u64> {
    Ok(u64::from(ctx.next_block()?.max_s))
}

/// Базовый блок симуляции: номер (а не «latest»: срок транзакции считан по времени этого же блока, решение 61) и
/// время симулированного блока. Время не задано (Base::from(номер)) — узел ставит сам: у BSC время базового +
/// timestampIncrement = 12 с (bsc 947ba1cb internal/ethapi/simulate.go#L56-L57, #L577-L583) — так симулируются только
/// вызовы без срока и без зависимости от времени (проверка поддержки метода). Задано (Base::timed, решение 127) —
/// blockOverrides.time (execution-apis 16caee27 src/schemas/execute.yaml#L100-L117: «Time must either increase or
/// remain constant relative to the previous block»; BSC требует строго больше времени базового — simulate.go#L584-L588).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Base {
    pub number: u64,
    pub time: Option<u64>,
}

impl Base {
    /// Что делает: время следующего блока — время родителя + шаг. Принимает: шаг (секунды), время родителя.
    /// Возвращает: время (с насыщением). Ошибок нет.
    pub(crate) fn next_time(step: u64, parent: u64) -> u64 {
        parent.saturating_add(step)
    }

    /// Что делает: время следующего блока по шагу площадки (dex.block_interval_ms). Принимает: окружение, время родителя.
    /// Возвращает: время. Ошибки: NotConfigured — интервал блока не задан (ctx_block.rs).
    pub(crate) fn next_of(ctx: &Ctx, parent: u64) -> GatewayResult<u64> {
        Ok(Self::next_time(step(ctx)?, parent))
    }

    /// Что делает: базовый блок с временем голова + шаг. Принимает: номер, время головы, шаг (секунды). Ошибок нет.
    pub fn timed(number: u64, head_time: u64, step: u64) -> Self {
        Self {
            number,
            time: Some(Self::next_time(step, head_time)),
        }
    }

    /// Что делает: базовый блок по шагу площадки. Принимает: окружение, номер, время родителя.
    /// Ошибки: NotConfigured — интервал блока не задан (ctx_block.rs).
    pub(crate) fn for_ctx(ctx: &Ctx, number: u64, parent: u64) -> GatewayResult<Self> {
        Ok(Self::timed(number, parent, step(ctx)?))
    }
}

impl From<u64> for Base {
    fn from(number: u64) -> Self {
        Base { number, time: None }
    }
}

/// Общий источник для симуляции перед отправкой (решение 127): свежая голова (node/heads.rs Heads::at — номер и время
/// одного и того же блока). Возвращает: базовый блок с временем по шагу площадки и время головы (секунды Unix) — от него
/// вызывающий считает срок транзакции (now + dex.deadline_s), так срок и симуляция — от одного блока.
/// Ошибки: как у Heads::at (StaleData — голова устарела; узел; BadResponse — нет timestamp); NotConfigured — шаг.
pub async fn head(ctx: &Ctx, heads: &Heads) -> GatewayResult<(Base, u64)> {
    let step = step(ctx)?;
    let (number, time) = heads.at(ctx).await?;
    Ok((Base::timed(number, time, step), time))
}
