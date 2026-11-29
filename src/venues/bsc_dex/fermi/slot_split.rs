//! Файл: venues/bsc_dex/fermi/slot_split.rs
//! Что делает: пачка eth_simulateV1 котировок слота (уровни Fermi, PropAMM, bopAMM), которая не влезла в предел газа
//! узла, делится пополам, пока каждая часть не уложится — как Multicall3 (node/multicall_split.rs, базовое поведение,
//! без настройки). Аудит RFQ 28.11.2026 п.9: раньше ошибка узла на пачке рвала весь снимок книги.
//! - Делится только отказ «out of gas» / «out of memory» (node::multicall_split::out_of_gas — тексты reth и geth со
//!   ссылками в шапке того файла) у части из ≥ 2 вызовов; вызовы котировок — view (quoteAmounts / quote / quoteRoute)
//!   и друг от друга не зависят, поэтому итог частей на том же блоке и кадре тот же, что у одной пачки.
//! - Один вызов, который сам не влезает, и любая другая ошибка — ошибка целиком, как раньше.
//!
//! Кто вызывает: fermi/levels.rs, fermi/prop_levels.rs, fermi/bop_cash.rs.
//! От чего зависит: fermi/slot_simulation.rs (run), node/multicall_split.rs (out_of_gas, halves).
//! Настройки: нет.
use super::super::node::multicall_split::{halves, out_of_gas};
use super::{Frame, Head, SimCall, slot};
use crate::gateway::errors::GatewayResult;
use serde_json::{Value, json};

/// Что делает: eth_simulateV1 вызовов с делением по отказу «out of gas» (шапка). Принимает: окружение, голову,
/// кадр, вызовы. Возвращает: итог каждого вызова по порядку. Ошибки: как slot::run (узел, StaleData, BadResponse).
pub(super) async fn run(
    ctx: &super::Ctx,
    head: &Head,
    frame: &Frame,
    calls: &[Value],
) -> GatewayResult<Vec<SimCall>> {
    let mut todo: Vec<std::ops::Range<usize>> = std::iter::once(0..calls.len()).collect();
    let mut out: Vec<Option<SimCall>> = (0..calls.len()).map(|_| None).collect();
    while let Some(r) = todo.pop() {
        match slot::run(ctx, head, frame, json!(calls[r.clone()])).await {
            Ok(rows) if rows.len() == r.len() => {
                for (i, row) in r.zip(rows) {
                    out[i] = Some(row);
                }
            }
            // Неполный ответ — пустой итог: вызывающий сверяет длину и сообщает BadResponse, как раньше.
            Ok(_) => return Ok(Vec::new()),
            Err(e) => match halves(&r) {
                Some((a, b)) if out_of_gas(&e) => {
                    todo.push(b);
                    todo.push(a);
                }
                _ => return Err(e),
            },
        }
    }
    Ok(out.into_iter().flatten().collect())
}
