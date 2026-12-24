//! Файл: core/restart_buy.rs
//! Что делает: решение 627 — покупка DEX, которую прервал перезапуск. До решения такая сделка всегда уходила человеку.
//! Теперь у площадки с закрытым путём (settings/closed_channels.rs) бот сначала спрашивает адаптер по строке попыток, записанной до
//! отправки (Venue::pending_for → resolve_trade, шаг risk.outcome_poll_s до risk.outcome_max_s). Невход бандла доказан
//! (gateway/expired.rs) — сделка закрыта без монет, человеку не уходит. Всё остальное — вошла, откатилась, строки нет, срок
//! вышел, сроки не заданы — человеку, как раньше: деньги уже потрачены или исход неясен. Другие площадки — без изменений.
//! Кто вызывает: core/ledger_load.rs (take), core/restart_resolve.rs (one).
//! От чего зависит: restart_cycle.rs (human), ledger.rs (finish), outcome_resolve.rs (cfg), dex_account.rs, gateway.
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s [площадка DEX].

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::gateway::errors::ErrorCode;
use crate::settings::closed_channels;

use super::deal::{Deal, Step};
use super::engine::Core;
use super::restart_cycle::{fresh, human};

/// Прерванные покупки, взятые на выяснение при запуске: шаг сделки уже Halted, как у прерванной продажи.
static TAKEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Берёт прерванную покупку на выяснение, если её стоит выяснять. Принимает: ядро, сделку из базы. Ошибок нет.
pub fn take(core: &Core, d: &Deal) -> bool {
    let ours = d.step == Step::Buying && d.buy.is_none() && closed_channels::on(&core.inner.deps.settings, &d.at.0);
    if ours {
        TAKEN.lock().unwrap_or_else(|p| p.into_inner()).insert(d.id.clone());
    }
    ours
}

/// Взята ли сделка как прерванная покупка. Ошибок нет.
pub fn waits(id: &str) -> bool {
    TAKEN.lock().unwrap_or_else(|p| p.into_inner()).contains(id)
}

/// Выяснение одной покупки (см. шапку). Возвращает: Ok(что выяснено) или Err(почему человеку — сделка уже отдана).
pub async fn one(core: &Core, d: &Deal) -> Result<String, String> {
    let Some(cfg) = super::outcome_resolve::cfg(core, &d.at) else {
        return human(core, &d.id, "не заданы risk.outcome_poll_s / risk.outcome_max_s").await;
    };
    let started = Instant::now();
    let acc = super::dex_account::of(core, d).ok().flatten();
    let gw = loop {
        match core.inner.deps.gw.get_as(&d.at, acc.as_ref()).await {
            Ok(g) => break g,
            Err(e) if started.elapsed() > cfg.max => {
                return human(core, &d.id, &format!("площадка {} не готова: {}", d.at.0, e.message)).await;
            }
            Err(_) => tokio::time::sleep(cfg.every).await,
        }
    };
    let (req, pend) = match gw.pending_for(&d.id).await {
        Ok(Some(x)) => x,
        Ok(None) => return human(core, &d.id, "запроса и «чем найти» покупки до отправки не записано").await,
        Err(e) => return human(core, &d.id, &format!("строка попыток не прочитана: {}", e.message)).await,
    };
    loop {
        match gw.resolve_trade(req.clone(), &pend).await {
            Err(e) if e.is_expired() => {
                let Some(mut deal) = fresh(core, &d.id) else {
                    return Err("сделка изменилась во время выяснения — итог не засчитан".into());
                };
                let why = format!("выяснено после перезапуска: покупка не вошла — {}", e.message);
                super::ledger::finish(core, &mut deal, Step::Closed, &why).await;
                return Ok("покупка не вошла, монет нет — сделка закрыта".into());
            }
            Ok(Some(r)) => {
                let why = format!("покупка вошла: {} по {} ({}) — монеты на кошельке", r.filled_qty, r.avg_price, r.venue_ref);
                return human(core, &d.id, &why).await;
            }
            Err(e) if matches!(e.code, ErrorCode::NotApplicable | ErrorCode::SwapReverted | ErrorCode::TxNotIncluded) => {
                return human(core, &d.id, &e.message).await;
            }
            _ if started.elapsed() > cfg.max => {
                return human(core, &d.id, "исход покупки не выяснен за risk.outcome_max_s").await;
            }
            _ => tokio::time::sleep(cfg.every).await,
        }
    }
}
