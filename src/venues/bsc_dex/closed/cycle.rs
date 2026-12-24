//! Файл: venues/bsc_dex/closed/cycle.rs
//! Что делает: решение 627 — отправка круга DEX ↔ DEX (исполнитель и заём) выбранным путём. Ethereum и готов хотя бы один
//! строитель — закрытый путь: круг берут те же, кто нас обгоняет, а откат там газа не стоит. Иначе — прежний вызов
//! exec/txs.rs send_tipped с теми же чаевыми и условием пулов, байт в байт. Минимум и чаевые круга считают прежние места
//! (exec/{cycle_steps, tip_cycle}.rs), здесь они не меняются. Условие пулов — только у секвенсора, строителям его не шлют.
//! Не вошёл — исход «не вошла» без газа: ошибкой подряд не считается (core/cycle_errors.rs), стопа и паузы монеты нет.
//! Кто вызывает: exec/{cycle_exec, cycle_flash_send}.rs — внутри restart_row::scope: запрос и «чем найти» уже там.
//! От чего зависит: closed/{path, send}.rs, exec/txs.rs. Настройки: через closed/builders.rs.

use alloy_primitives::{Address, Bytes, U256};
use serde_json::{Map, Value};

use crate::core::types::TradeRequest;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::exec::txs::{self, Done, Env};
use super::super::wallet::nonce::Slot;
use super::path::{self, Purpose};

/// Чаевые круга: (за газ, посчитаны ли для строителей) и условие пулов.
type Tips<'a> = (Option<(u128, bool)>, Option<&'a Map<String, Value>>);

/// Отправляет круг. Принимает: окружение, место в очереди, (адрес, данные, сумма), предел цены газа пары, (чаевые за газ,
/// условие пулов) — как у send_tipped, запрос круга; у чаевых — ещё и «посчитаны для строителей». Такой круг, когда готовых
/// строителей к отправке не осталось, не уходит (решение 643): в открытом канале Ethereum поднятых чаевых нет. Ошибки: как exec/txs.rs send_tipped и closed/send.rs send.
pub async fn send(
    env: &Env,
    slot: &Slot,
    call: (Address, Bytes, U256),
    cap: Option<U256>,
    (tip, known): Tips<'_>,
    req: &TradeRequest,
) -> GatewayResult<Done> {
    let own = tip.map(|t| t.0);
    match path::choose(&env.ctx, Purpose::Cycle) {
        Some(p) => Box::pin(super::send::send(env, slot, &p, call, (None, cap), (None, own), req)).await,
        None if tip.is_some_and(|t| t.1) => {
            let why = "Все строители выключились, пока собирался круг, а чаевые посчитаны для них — не отправлено";
            Err(env.ctx.err(ErrorCode::NotConfigured, why))
        }
        None => txs::send_tipped(env, slot, call, true, None, cap, (own, known)).await,
    }
}
