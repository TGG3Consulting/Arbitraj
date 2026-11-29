//! Файл: venues/bsc_dex/hanji/routing_firm.rs
//! Что делает: финальная проверка билета Hanji от кошелька (симуляция исполнителя на блоке книги) и полный газ — тем же
//! расчётом, что у Hashflow (exec/cycle_gas.rs priced + simulated: цена газа сети по модели dex.gas_mode, у Base —
//! плата L1 OP Stack), а не потолком maxFeePerGas × лимит (аудит исполнения 28.11.2026, п. C). Каждый отказ — с
//! причиной (п. 6: причина отказа источника — в заметку котировки, hanji/routing.rs).
//! Кто вызывает: hanji/routing.rs (consider) на финальной стадии котировки.
//! От чего зависит: hanji/wire.rs (simulate), hanji/book.rs (header_at), exec/cycle_gas.rs, send (каналы), quote/gas.rs.
//! Настройки: hanji.gas_budget_native (предел газа), send.* и channel.* (каналы), dex.gas_mode — через вызываемые.

use super::routing::Ticket;
use super::wire;
use crate::core::types::{Quote, SendMethod, Side};
use crate::venues::bsc_dex::{exec, num, parts::Parts, send};

/// Что делает: проверяет билет от кошелька и ставит в котировку фактическую цену и газ.
/// Принимает: части площадки, индикативную котировку и билет. Возвращает: исполнимую котировку и билет.
/// Ошибки: Err(причина) — симуляция откатилась, канал с чаевыми или не одиночный, газ не посчитан или выше
/// hanji.gas_budget_native, блок книги заменён, суммы не в числах.
pub(super) async fn firm(
    p: &Parts,
    mut q: Quote,
    mut t: Ticket,
) -> Result<(Quote, Ticket), String> {
    let h = &t.book.head;
    let ctx = &p.ctx;
    let (spent, received, _, used) = wire::simulate(ctx, h, &t.order)
        .await
        .map_err(|e| format!("симуляция исполнителя: {}", e.message))?;
    let channels = send::select(ctx, &p.stats).map_err(|e| format!("каналы: {}", e.message))?;
    if send::tip(&channels).is_some() || channels.iter().any(|r| r.method != SendMethod::Single) {
        return Err("канал отправки с чаевыми или не одиночный — Hanji отправляется одной транзакцией без чаевых".into());
    }
    let data = t.order.data().ok_or("calldata билета не собрана")?;
    let mut gq = p.quoting();
    gq.gas = gq
        .gas
        .for_quote(ctx, &p.heads)
        .await
        .map_err(|e| format!("цена газа: {}", e.message))?;
    let bill = exec::cycle_gas::priced(&gq, t.order.payer, (t.order.executor, data))
        .await
        .map_err(|e| format!("цена газа: {}", e.message))?;
    let fees = exec::cycle_gas::simulated(&gq, bill, used, 0, 0)
        .map_err(|e| format!("плата L1: {}", e.message))?;
    t.gas = num::to_decimal(fees.wei(), 18).ok_or("газ не переводится в число")?;
    if t.gas > t.book.config.gas {
        return Err(format!(
            "газ {} выше hanji.gas_budget_native {}",
            t.gas.normalize(),
            t.book.config.gas.normalize()
        ));
    }
    let tag = serde_json::json!(format!("0x{:x}", h.number.to::<u64>()));
    let now = super::book::header_at(ctx, tag)
        .await
        .map_err(|e| format!("блок книги: {}", e.message))?;
    if now.hash != h.hash {
        return Err(format!("блок книги {} заменён (реорганизация)", h.number));
    }
    let buy = q.side == Side::Buy;
    let gross = num::to_decimal(if buy { spent } else { received }, t.decs.1)
        .ok_or("сумма симуляции не переводится в число")?;
    q.avg_price = gross.checked_div(q.qty).ok_or("нулевой объём")?;
    q.costs[0].amount = t.gas;
    if let Some(r) = q.route.as_mut() {
        r.executable = true;
        r.gas_units = used;
        r.exec_note = None;
    }
    Ok((q, t))
}
