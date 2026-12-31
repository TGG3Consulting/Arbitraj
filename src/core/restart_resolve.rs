//! Файл: core/restart_resolve.rs
//! Что делает: решение 497 (S1, Р17.1, Р18) — при запуске бот сам выясняет исход продажи сделки, которая шла при остановке
//! (core/ledger_load.rs ставит Halted и отдаёт список сюда). Задача — классом срочности Trade. На сделку:
//! 1. площадка готова (шлюз отдаёт адаптер кошелька сделки; ждём с шагом risk.outcome_poll_s до risk.outcome_max_s);
//! 2. запрос и «чем найти», записанные адаптером до отправки (Venue::pending_for); записи нет — человек (ledger_load::interrupt);
//! 3. исход — Venue::resolve_trade(запрос, «чем найти») с шагом risk.outcome_poll_s до risk.outcome_max_s
//!    («не найден» = «пока не найден», повторной постановки ордера нет никогда):
//!    - отмена в блоке (TxNotIncluded с хешем отмены) — монета на кошельке: режим застрявшей монеты (stuck::handle, решение 229);
//!    - бандл закрытой продажи Ethereum истёк, или она ждала строителя (решение 670) — продажа продолжается (closed_wait.rs);
//!    - продажа вошла (исходная, замещение или вариант) — засчитывается ботом (Р17.1 вариант А): sell::filled, как у живого пути;
//!    - не выяснено до предела / площадка не умеет / разбор не удался — человек (interrupt).
//!
//! Пока сделка выясняется (NOW), её ручные кнопки отказывают (blocked); перед засчётом она перечитывается под замком (fresh).
//! По окончании — сводка deal.restart_summary (всего, выяснено ботом, человеку — с причинами).
//! Решения 569, 571, 627: сделки цикла DEX ↔ DEX, обмена выручки, прерванная покупка — restart_{cycle, convert, buy}.rs.
//! Кто вызывает: core/ledger_load.rs (spawn).
//! От чего зависит: ledger_load.rs (interrupt), outcome_resolve.rs (cfg), stuck.rs, dex_account.rs, ledger.rs (save).
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s (по площадке; не заданы — человек).

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::gateway::errors::ErrorCode;

use super::deal::Step;
use super::engine::{Core, lk};
use super::stuck_reason::StuckReason;

/// Строка хронологии на время выяснения.
pub const RESOLVING: &str = "Сделка прервана перезапуском — выясняется после перезапуска (бот проверяет исход продажи сам)";

/// Причина продажи для хронологии и итога (sell::filled) — выяснено после перезапуска.
pub const AFTER: &str = "выяснено после перезапуска";

/// Аудит 3A А1 (T Ж): сделки, исход которых выясняется сейчас. Ручные кнопки сделки по ним отказывают (blocked).
static NOW: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Выясняется ли сделка после перезапуска. Принимает: id сделки. Ошибок нет.
pub fn resolving(id: &str) -> bool {
    NOW.lock().unwrap_or_else(|p| p.into_inner()).contains(id)
}

/// Отказ ручной кнопки сделки, пока её исход выясняется (core/commands.rs): Some(текст отказа); None — можно. Ошибок нет.
pub fn blocked(id: &str) -> Option<String> {
    resolving(id).then(|| {
        format!("Сделка {id} выясняется после перезапуска — бот проверяет исход продажи сам; дождитесь сводки")
    })
}

/// Сделки, которые выясняются сейчас (аудит 4 N4 — кнопки по кошельку). Ошибок нет.
pub fn now_all() -> Vec<String> {
    NOW.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect()
}

/// Снимает отметку «выясняется». Ошибок нет.
fn done(id: &str) {
    NOW.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
}

/// Аудит 3A А1: сделка, перечитанная под замком ядра; None — она уже не остановлена (Halted, «выясняется») или закрыта.
fn fresh(core: &Core, id: &str) -> Option<super::deal::Deal> {
    let m = lk(&core.inner.deals);
    m.get(id)
        .filter(|d| d.step == Step::Halted && resolving(id))
        .cloned()
}

/// Итог выяснения сделки: ботом — что; человеку — почему.
enum End {
    Auto(String),
    Human(String),
}

/// Что делает: запустить выяснение (см. шапку) отдельной задачей класса Trade. Принимает: ядро, id сделок. Ошибок нет.
pub fn spawn(core: &Core, deals: Vec<String>) {
    // Аудит 4 N3: метка «выясняется» — синхронно, до старта задачи: кнопки заблокированы с первой секунды.
    NOW.lock()
        .unwrap_or_else(|p| p.into_inner())
        .extend(deals.iter().cloned());
    let c = core.clone();
    tokio::spawn(crate::gateway::urgency::scope(
        crate::gateway::urgency::Urgency::Trade,
        async move {
            let total = deals.len();
            let (mut auto, mut human) = (Vec::new(), Vec::new());
            for id in deals {
                let end = one(&c, &id).await;
                done(&id);
                match end {
                    End::Auto(t) => auto.push(format!("{id}: {t}")),
                    End::Human(t) => human.push(format!("{id}: {t}")),
                }
            }
            let mut text = format!(
                "🔴 Сделки после перезапуска: {total}\nВыяснено ботом: {}",
                auto.len()
            );
            for a in &auto {
                text.push_str(&format!("\n🟢 {a}"));
            }
            text.push_str(&format!("\nНужна проверка человеком: {}", human.len()));
            for h in &human {
                text.push_str(&format!("\n🔴 {h}"));
            }
            c.inner
                .deps
                .notify("deal.restart_summary", None, &text)
                .await;
        },
    ));
}

/// В человека: «прервана перезапуском — проверьте вручную» с причиной. Ошибок нет.
async fn to_human(core: &Core, id: &str, why: String) -> End {
    let found = fresh(core, id);
    if let Some(mut d) = found {
        d.step = Step::Selling;
        d.note(format!("Выяснение после перезапуска: {why}"));
        super::ledger_load::interrupt(core, &mut d).await;
    }
    End::Human(why)
}

/// Выяснение одной сделки. Ошибок нет: всё — в итог.
async fn one(core: &Core, id: &str) -> End {
    let found = lk(&core.inner.deals).get(id).cloned();
    let Some(d) = found else {
        return End::Human("сделки нет в учёте".into());
    };
    // Решения 569, 571: сделка цикла / обмена выручки — своя ветка (человеку — прямым interrupt, Н8).
    let branch = if d.plan.get("cycle").is_some() {
        Some(super::restart_cycle::one(core, &d).await)
    } else if d.plan.get("convert").is_some() {
        Some(super::restart_convert::one(core, &d).await)
    } else if super::restart_buy::waits(id) {
        Some(super::restart_buy::one(core, &d).await)
    } else {
        None
    };
    if let Some(r) = branch {
        return r.map_or_else(End::Human, End::Auto);
    }
    let Some(cfg) = super::outcome_resolve::cfg(core, &d.at) else {
        return to_human(core, id, "не заданы risk.outcome_poll_s / risk.outcome_max_s".into()).await;
    };
    let started = Instant::now();
    let acc = super::dex_account::of_deal(core, id).ok().flatten();
    let gw = loop {
        match core.inner.deps.gw.get_as(&d.at, acc.as_ref()).await {
            Ok(g) => break g,
            Err(e) if started.elapsed() > cfg.max => {
                return to_human(
                    core,
                    id,
                    format!("площадка {} не готова: {}", d.at.0, e.message),
                )
                .await;
            }
            Err(_) => tokio::time::sleep(cfg.every).await,
        }
    };
    let (req, pend) = match gw.pending_for(id).await {
        Ok(Some(x)) => x,
        // Решение 670: продажа ждала строителя — ничего не подписано.
        Ok(None) if d.builder_wait => {
            let text = "продажа ждала строителя блоков, отправки не было";
            return super::closed_wait::resume(core, fresh(core, id), text).map_or_else(End::Human, End::Auto);
        }
        Ok(None) => {
            return to_human(
                core,
                id,
                "запроса и «чем найти» до отправки не записано".into(),
            )
            .await;
        }
        Err(e) => {
            return to_human(
                core,
                id,
                format!("строка попыток не прочитана: {}", e.message),
            )
            .await;
        }
    };
    loop {
        match gw.resolve_trade(req.clone(), &pend).await {
            Ok(Some(r)) if r.filled_qty > rust_decimal::Decimal::ZERO => {
                // Р17.1 вариант А: вошедшая продажа засчитывается ботом — та же функция закрытия, что у живого пути.
                let Some(mut deal) = fresh(core, id) else {
                    return End::Human(
                        "сделка изменилась во время выяснения — засчёт не выполнен".into(),
                    );
                };
                deal.step = Step::Selling;
                deal.note(format!(
                    "Выяснено после перезапуска: продажа вошла — {} по {} ({})",
                    r.filled_qty, super::quote_unit::px(&r), r.venue_ref
                ));
                let t = format!("продажа вошла: {} по {}", r.filled_qty, super::quote_unit::px(&r));
                super::sell::filled(core, deal, r, AFTER).await;
                return End::Auto(t);
            }
            Ok(Some(_)) => {
                return to_human(
                    core,
                    id,
                    "продажа не исполнилась (выяснено после перезапуска)".into(),
                )
                .await;
            }
            Err(e)
                if e.code == ErrorCode::TxNotIncluded
                    && e.tx.as_ref().is_some_and(|t| t.cancel_hash.is_some()) =>
            {
                let Some(mut deal) = fresh(core, id) else {
                    return End::Human(
                        "сделка изменилась во время выяснения — режим застрявшей монеты не включён"
                            .into(),
                    );
                };
                deal.step = Step::Selling;
                deal.note("Выяснено после перезапуска: продажа не вошла, nonce занят отменой — монета на кошельке");
                super::stuck::handle(core, deal, StuckReason::Cancelled(e.message.clone())).await;
                return End::Auto("отмена вошла — режим застрявшей монеты".into());
            }
            // Решение 670: бандл истёк, невход доказан — газа нет, продажа идёт дальше сама.
            Err(e) if e.is_expired() => {
                return super::closed_wait::resume(core, fresh(core, id), &e.message).map_or_else(End::Human, End::Auto);
            }
            Err(e) if e.code == ErrorCode::NotApplicable => {
                return to_human(core, id, e.message).await;
            }
            _ if started.elapsed() > cfg.max => {
                return to_human(core, id, "исход не выяснен за risk.outcome_max_s".into()).await;
            }
            _ => tokio::time::sleep(cfg.every).await,
        }
    }
}

#[cfg(test)]
#[path = "restart_filled_tests.rs"]
mod filled_tests;
