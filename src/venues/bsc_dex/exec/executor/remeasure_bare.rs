//! Файл: venues/bsc_dex/exec/executor/remeasure_bare.rs
//! Что делает: решение 526 (живой случай BILL 14.12, сделка 20261214223348961BILL: «проба исполнителя откатилась — код
//! 3: execution reverted: 0x» ×11) — исполнители v5/v6 собраны с debug.revertStrings 'strip' (contracts/build.mjs,
//! build-v6.mjs; решение 488), откат require(received >= minOut, "minOut") приходит БЕЗ текста. Здесь:
//! 1) классификатор пустого отката (is_bare_revert): код 3, данных отката нет, после «execution reverted» нет
//!    hex-хвоста (любая форма текста: «execution reverted», «execution reverted:», «execution reverted: 0x»); непустой
//!    hex (селектор Error / кастомная ошибка) — не пустой откат;
//! 2) факт пробы для текста ошибки (gateway/sell_probe.rs): реальный выход R при модели X по долям, блок и время.
//!
//! Причина пустого отката подтверждается в remeasure.rs: та же проба с minOut 1 ед. на том же блоке прошла и R < minOut.
//! Кто вызывает: exec/executor/remeasure.rs.
//! От чего зависит: check/simulate.rs (CallResult), gateway/sell_probe.rs, gateway/errors.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::TradeRequest;
use crate::gateway::buy_bound;
use crate::gateway::errors::GatewayError;
use crate::gateway::sell_probe::SellProbe;

use super::super::super::check::simulate::CallResult;

/// Начало текста узла при откате (eth_simulateV1 CallResult.error.message; факты журнала PIG 09.11 и BILL 14.12).
const REVERTED: &str = "execution reverted";

/// Пустой ли откат: не успех, код 3, данных нет (None или пусто), после «execution reverted» — ничего, «:» или «0x»
/// без байтов. Принимает: итог вызова. Возвращает: да/нет. Ошибок нет.
pub fn is_bare_revert(r: &CallResult) -> bool {
    let Some(e) = r.error.as_ref().filter(|_| !r.ok()) else {
        return false;
    };
    if e.code != super::remeasure::REVERT_CODE || e.data.as_ref().is_some_and(|d| !d.is_empty()) {
        return false;
    }
    let Some(tail) = e.message.trim().strip_prefix(REVERTED) else {
        return false;
    };
    let tail = tail.trim_start_matches(':').trim();
    tail.is_empty() || tail.eq_ignore_ascii_case("0x")
}

/// Дописывает к ошибке факт пробы (gateway/sell_probe.rs). Принимает: ошибку, факт, ожидаемый выход по долям.
/// Возвращает: ошибку с дополненным текстом. Ошибок нет.
pub fn tag(mut e: GatewayError, p: &SellProbe, exp: &[(Decimal, Decimal)]) -> GatewayError {
    let legs: Vec<Decimal> = exp.iter().map(|(e, _)| *e).collect();
    e.message = format!("{}; {}", e.message, p.text(&legs));
    e
}

/// Факт пробы. Принимает: признак minOut, R, по долям (ожидаемый, налог), единицу, (блок, время). Ошибок нет.
pub fn fact(
    min_out: bool,
    real_out: Option<Decimal>,
    exp: &[(Decimal, Decimal)],
    unit: &str,
    (block, ts): (u64, u64),
) -> SellProbe {
    SellProbe {
        min_out,
        real_out,
        model: exp.iter().map(|(e, _)| *e).sum(),
        unit: unit.to_string(),
        block,
        ts,
    }
}

/// Решение 591 (В10): проба покупки с границей по порогу прибыли откатилась по minOut (текст или пустой откат v5/v6) —
/// «цена ушла» (пересчёт 381), а не пауза. Второй пробы для пустого отката нет: лишний запрос к узлу на пути сделки;
/// иная причина стоит не больше exec.dex_buy_replan_max витков. Без признака и у продажи ошибка прежняя.
/// Принимает: запрос, итог пробы, ошибку. Ошибок нет.
pub fn buy_short(req: &TradeRequest, r: &CallResult, e: GatewayError) -> GatewayError {
    if super::remeasure::is_min_out(r) || is_bare_revert(r) {
        return buy_bound::moved(req, e);
    }
    e
}
