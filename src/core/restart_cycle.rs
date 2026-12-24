//! Файл: core/restart_cycle.rs
//! Что делает: решение 569 (Б5, Н8; найденный дефект режима кошелька) — выяснение исхода сделки цикла DEX ↔ DEX (оба
//! режима), которая была открыта при остановке процесса: ветка restart_resolve::one для сделки с `cycle` в плане.
//! Площадка готова (кошелёк сделки, шаг risk.outcome_poll_s до risk.outcome_max_s) → строка попыток nonce с id сделки
//! (Venue::pending_for — её пишет адаптер внутри restart_row::scope, этап 6) → запрос цикла из плана сделки (cycle,
//! input, min_out) → Venue::resolve_cycle тем же шагом и сроком → итог в существующий cycle_deal::settle_unknown: в блоке
//! — учёт по факту (Closed), откат — газ в затраты (Closed), не исполнен — Closed, не выяснен — Halted.
//! Все выходы «к человеку» — прямым ledger_load::interrupt (шаг сделки не меняется на Selling — Н8): строки нет («не
//! отправляли» от «строка потерялась» бот не отличает — честно человеку), сроки не заданы, площадка не готова, срок вышел.
//! Кто вызывает: core/restart_resolve.rs (one).
//! От чего зависит: cycle_deal.rs (settle_unknown), ledger_load.rs (interrupt), outcome_resolve.rs (cfg), dex_account.rs,
//! gateway (pending_for, resolve_cycle).
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s [площадка DEX] (не заданы — человек).

use std::time::Instant;

use rust_decimal::Decimal;

use crate::core::types::{CycleTradeRequest, DexCycle};
use crate::gateway::errors::{ErrorCode, GatewayError};

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что делает: выяснение одной сделки цикла (см. шапку). Принимает: ядро, сделку (Halted «выясняется»). Возвращает:
/// Ok(что выяснено ботом) или Err(почему человеку — сделка уже отдана человеку). Ошибок сверх Err нет.
pub async fn one(core: &Core, d: &Deal) -> Result<String, String> {
    let Some(cfg) = super::outcome_resolve::cfg(core, &d.at) else {
        return human(
            core,
            &d.id,
            "не заданы risk.outcome_poll_s / risk.outcome_max_s",
        )
        .await;
    };
    let req = match request(d) {
        Ok(r) => r,
        Err(why) => return human(core, &d.id, &why).await,
    };
    let started = Instant::now();
    let acc = super::dex_account::of(core, d).ok().flatten();
    let gw = loop {
        match core.inner.deps.gw.get_as(&d.at, acc.as_ref()).await {
            Ok(g) => break g,
            Err(e) if started.elapsed() > cfg.max => {
                return human(
                    core,
                    &d.id,
                    &format!("площадка {} не готова: {}", d.at.0, e.message),
                )
                .await;
            }
            Err(_) => tokio::time::sleep(cfg.every).await,
        }
    };
    let pend = match gw.pending_for(&d.id).await {
        Ok(Some((_, p))) => p,
        Ok(None) => {
            return human(
                core,
                &d.id,
                "запроса и «чем найти» цикла до отправки не записано",
            )
            .await;
        }
        Err(e) => {
            return human(
                core,
                &d.id,
                &format!("строка попыток не прочитана: {}", e.message),
            )
            .await;
        }
    };
    let bnb = d
        .plan
        .pointer("/quote/bnb_usdt")
        .and_then(|v| serde_json::from_value::<Decimal>(v.clone()).ok())
        .unwrap_or_default();
    let e = GatewayError::new(
        ErrorCode::OutcomeUnknown,
        Some(d.at.clone()),
        "цикл: исход выясняется после перезапуска",
    );
    loop {
        let found = match gw.resolve_cycle(req.clone(), &pend).await {
            Ok(Some(r)) => Some(Ok(r)),
            Err(x) if matches!(x.code, ErrorCode::SwapReverted | ErrorCode::TxNotIncluded) => {
                Some(Err(x))
            }
            Err(x) if x.code == ErrorCode::NotApplicable => {
                return human(core, &d.id, &x.message).await;
            }
            _ => None,
        };
        if let Some(f) = found {
            let Some(mut deal) = fresh(core, &d.id) else {
                return Err("сделка изменилась во время выяснения — итог не засчитан".into());
            };
            let t = match &f {
                Ok(r) => format!("цикл выяснен: tx {}", r.trade.venue_ref),
                Err(x) => format!("цикл не исполнился: {}", x.message),
            };
            super::cycle_deal::settle_unknown(core, &mut deal, bnb, &e, Some(f)).await;
            return Ok(t);
        }
        if started.elapsed() > cfg.max {
            return human(core, &d.id, "исход цикла не выяснен за risk.outcome_max_s").await;
        }
        tokio::time::sleep(cfg.every).await;
    }
}

/// Запрос цикла из плана сделки (cycle, input, min_out — CyclePlan). Ошибки: план не разобран.
pub fn request(d: &Deal) -> Result<CycleTradeRequest, String> {
    let g = |k: &str| {
        d.plan
            .get(k)
            .cloned()
            .ok_or_else(|| format!("в плане цикла нет поля {k}"))
    };
    let cycle: DexCycle =
        serde_json::from_value(g("cycle")?).map_err(|e| format!("план цикла: {e}"))?;
    let input: Decimal =
        serde_json::from_value(g("input")?).map_err(|e| format!("план цикла: {e}"))?;
    let min_out: Decimal =
        serde_json::from_value(g("min_out")?).map_err(|e| format!("план цикла: {e}"))?;
    Ok(CycleTradeRequest {
        venue: d.at.clone(),
        deal_id: d.id.clone(),
        cycle,
        input,
        min_out,
    })
}

/// Свежая копия сделки, если она всё ещё остановлена и выясняется. Ошибок нет.
pub(super) fn fresh(core: &Core, id: &str) -> Option<Deal> {
    let m = lk(&core.inner.deals);
    m.get(id)
        .filter(|d| d.step == Step::Halted && super::restart_resolve::resolving(id))
        .cloned()
}

/// Человеку: «прервана перезапуском — проверьте вручную» прямым interrupt (Н8). Возвращает: Err(почему). Ошибок нет.
pub(super) async fn human(core: &Core, id: &str, why: &str) -> Result<String, String> {
    if let Some(mut d) = fresh(core, id) {
        d.note(format!("Выяснение после перезапуска: {why}"));
        super::ledger_load::interrupt(core, &mut d).await;
    }
    Err(why.to_string())
}
