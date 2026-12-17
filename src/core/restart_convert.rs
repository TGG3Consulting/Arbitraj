//! Файл: core/restart_convert.rs
//! Что делает: решение 571 (design раздел 6, «Конвертация выручки»; F66, F70) — сделка обмена выручки (`convert` в плане),
//! открытая при остановке процесса. Порядок записи обмена: (1) сделка сохранена, (2) converting = id в копилке, (3)
//! отправка. Поэтому: converting ≠ id — отправки не было: Closed «обмен не отправлялся», копилка цела; converting = id —
//! строка попыток с id сделки (Venue::pending_for; её пишут формы прямая и умная): нет — человек (interrupt; converting
//! остаётся до его решения — «не отправляли» от «строка потерялась» не отличить); есть — Venue::dex_convert_resolve с
//! шагом risk.outcome_poll_s до risk.outcome_max_s → proceeds_deal::settle (исполнен / не исполнен) или человек.
//! Кто вызывает: core/restart_resolve.rs (one).
//! От чего зависит: proceeds_pot.rs, proceeds_settle.rs (settle), restart_cycle.rs (human), outcome_resolve.rs (cfg),
//! dex_account.rs, gateway (pending_for, dex_convert_resolve).
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s [площадка DEX] (не заданы — человек).

use std::time::Instant;

use rust_decimal::Decimal;

use crate::core::types::Asset;
use crate::gateway::errors::ErrorCode;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что делает: выяснение одной сделки обмена (см. шапку). Принимает: ядро, сделку. Возвращает: Ok(что выяснено) или
/// Err(почему человеку). Ошибок сверх Err нет.
pub async fn one(core: &Core, d: &Deal) -> Result<String, String> {
    let c = d.plan.get("convert").cloned().unwrap_or_default();
    let pot = c
        .get("pot")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();
    let spent: Vec<String> =
        serde_json::from_value(c.get("cycles").cloned().unwrap_or_default()).unwrap_or_default();
    let native: Decimal =
        serde_json::from_value(c.get("native").cloned().unwrap_or_default()).unwrap_or_default();
    let converting = super::proceeds_pot::get(core, &pot).and_then(|p| p.converting);
    if converting.as_deref() != Some(d.id.as_str()) {
        let Some(mut deal) = lk(&core.inner.deals).get(&d.id).cloned() else {
            return Err("сделки нет в учёте".into());
        };
        super::ledger::finish(
            core,
            &mut deal,
            Step::Closed,
            "обмен выручки не отправлялся (перезапуск до отправки)",
        )
        .await;
        return Ok("обмен не отправлялся — копилка цела".into());
    }
    let Some(cfg) = super::outcome_resolve::cfg(core, &d.at) else {
        return super::restart_cycle::human(
            core,
            &d.id,
            "не заданы risk.outcome_poll_s / risk.outcome_max_s",
        )
        .await;
    };
    let cur = Asset {
        chain: d.direction.asset.chain.clone(),
        ticker: c
            .get("currency")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string(),
        contract: c
            .get("token")
            .and_then(|x| serde_json::from_value(x.clone()).ok()),
    };
    let started = Instant::now();
    let acc = super::dex_account::of(core, d).ok().flatten();
    let gw = loop {
        match core.inner.deps.gw.get_as(&d.at, acc.as_ref()).await {
            Ok(g) => break g,
            Err(e) if started.elapsed() > cfg.max => {
                let why = format!("площадка {} не готова: {}", d.at.0, e.message);
                return super::restart_cycle::human(core, &d.id, &why).await;
            }
            Err(_) => tokio::time::sleep(cfg.every).await,
        }
    };
    let (req, pend) = match gw.pending_for(&d.id).await {
        Ok(Some(x)) => x,
        Ok(None) => {
            return super::restart_cycle::human(
                core,
                &d.id,
                "строки попыток обмена с id сделки нет",
            )
            .await;
        }
        Err(e) => {
            let why = format!("строка попыток не прочитана: {}", e.message);
            return super::restart_cycle::human(core, &d.id, &why).await;
        }
    };
    loop {
        let found = match gw.dex_convert_resolve(&cur, req.clone(), &pend).await {
            Ok(Some(r)) => Some(Ok(r)),
            Err(x) if matches!(x.code, ErrorCode::SwapReverted | ErrorCode::TxNotIncluded) => {
                Some(Err(x))
            }
            Err(x) if x.code == ErrorCode::NotApplicable => {
                return super::restart_cycle::human(core, &d.id, &x.message).await;
            }
            _ => None,
        };
        if let Some(f) = found {
            let Some(mut deal) = lk(&core.inner.deals).get(&d.id).cloned() else {
                return Err("сделки нет в учёте".into());
            };
            let t = if f.is_ok() {
                "обмен исполнен"
            } else {
                "обмен не исполнен"
            };
            super::proceeds_settle::settle(core, &mut deal, (&pot, &spent), native, f, None).await;
            return Ok(t.into());
        }
        if started.elapsed() > cfg.max {
            return super::restart_cycle::human(
                core,
                &d.id,
                "исход обмена не выяснен за risk.outcome_max_s",
            )
            .await;
        }
        tokio::time::sleep(cfg.every).await;
    }
}
