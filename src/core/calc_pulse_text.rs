//! Файл: core/calc_pulse_text.rs
//! Что делает: решение 582 (часть E) — переходы и тексты сторожа «расчёты встали» (core/calc_pulse.rs): тревога
//! core.calc_stalled (журнал Warn + уведомление) с цифрами окна, пинок ожиданий каждое окно простоя (cpu_budget::kick_all
//! и gateway/wait_board.rs ring_all — места не выдаются, И7; запись core.calc_kick), восстановление core.calc_resumed с
//! длительностью простоя (журнал Info + уведомление); проверка правила порога N ≥ 4·T (запись Warn core.calc_pulse).
//! Свою запись журнала пишут оба события — выключенное событие второй не делает (notify/journal_off.rs OWN_RECORD).
//! Кто вызывает: core/calc_pulse.rs (run).
//! От чего зависит: core/calc_pulse.rs (Hit, Pulse), core/deps.rs (журнал, уведомления), gateway/{cpu_budget,
//! urgency, wait_board}.rs, serde_json.
//! Настройки: нет своих (N и T передаёт calc_pulse.rs).

use std::time::{Duration, Instant};

use serde_json::json;

use crate::gateway::cpu_budget;
use crate::gateway::urgency::Urgency;
use crate::gateway::wait_board;
use crate::storage::journal::Level;

use super::calc_pulse::{Hit, Pulse};
use super::engine::Core;

/// Событие уведомлений: расчёты встали.
pub const CODE_STALLED: &str = "core.calc_stalled";
/// Событие уведомлений: расчёты снова идут.
pub const CODE_RESUMED: &str = "core.calc_resumed";

/// Правило порога: N ≥ 4·T, иначе одна запись Warn. Принимает: ядро, окно, срок (None — не задан). Ошибок нет.
pub async fn check_rule(core: &Core, n: Duration, t: Option<Duration>) {
    let Some(t) = t.filter(|t| n < *t * 4) else {
        return;
    };
    let text = format!(
        "Сторож расчётов: окно profit.calc_stall_alert_s {} с меньше 4 × profit.calc_timeout_ms ({} мс) — возможны \
         ложные тревоги; совет: не меньше max(60, 4·T) = {} с",
        n.as_secs(),
        t.as_millis(),
        (t * 4).as_secs().max(60)
    );
    core.inner.deps.log(Level::Warn, "core.calc_pulse", None, text, None).await;
}

/// Человеческий текст правила. Ошибок нет.
pub fn rule_text(h: &Hit) -> String {
    match h {
        Hit::NoPasses { ticks, inflight } => {
            format!("R1: тики идут (+{ticks}), а ни один пересчёт монеты не кончился (идут {inflight})")
        }
        Hit::NoCalcs { inflight } => format!("R2: идут расчёты кандидатов ({inflight}), ни один не кончился"),
        Hit::CycleLong { venue, ms } => {
            format!("R3: поиск циклов DEX ↔ DEX на {venue} идёт {:.1} с — дольше окна", *ms as f64 / 1000.0)
        }
        Hit::AllLate { venue, late } => {
            format!("R4: у площадки {venue} все пересчёты окна отложены по сроку profit.calc_timeout_ms ({late})")
        }
        Hit::QueueOld { venue, class, ms } => format!(
            "R5: очередь узла {venue}: {} ждёт {ms} мс — дольше profit.calc_timeout_ms",
            Urgency::NAMES.get(*class).copied().unwrap_or("?")
        ),
        Hit::Detached { alive, ms } => {
            format!("R6: отвязанная котировка DEX живёт {:.1} с — дольше окна (живых {alive})", *ms as f64 / 1000.0)
        }
    }
}

/// Цифры окна: (текст, данные). Принимает: снимки начала и конца окна. Ошибок нет.
pub fn numbers(prev: &Pulse, cur: &Pulse) -> (String, serde_json::Value) {
    let c = &cur.cpu;
    let mut text = format!(
        "тики +{}; пересчётов монет начато +{}, кончено +{} (идут {}); расчётов кандидатов кончено +{} (идут {}); \
         места счёта: занято {}, ждут Deal/Calc/фон {}/{}/{}; отвязанных котировок DEX {}",
        cur.ticks.saturating_sub(prev.ticks),
        cur.passes.0.saturating_sub(prev.passes.0),
        cur.passes.1.saturating_sub(prev.passes.1),
        cur.passes.0.saturating_sub(cur.passes.1),
        cur.calcs.1.saturating_sub(prev.calcs.1),
        cur.calcs.0.saturating_sub(cur.calcs.1),
        c.used,
        c.waiting[0],
        c.waiting[1],
        c.waiting[2],
        cur.detached.0
    );
    for (v, q) in &cur.queues {
        let parts: Vec<String> = (0..Urgency::COUNT)
            .filter(|i| q.waiting[*i] > 0)
            .map(|i| format!("{} {} (старейший {} мс)", Urgency::NAMES[i], q.waiting[i], q.oldest_ms[i]))
            .collect();
        if !parts.is_empty() {
            text.push_str(&format!("; очередь узла {v}: {}", parts.join(", ")));
        }
    }
    let queues: serde_json::Map<String, serde_json::Value> = cur
        .queues
        .iter()
        .map(|(v, q)| (v.clone(), json!({"waiting": q.waiting, "oldest_ms": q.oldest_ms, "wakes": q.wakes, "grants": q.grants})))
        .collect();
    let data = json!({
        "ticks": cur.ticks.saturating_sub(prev.ticks), "passes": [cur.passes.0, cur.passes.1],
        "calcs": [cur.calcs.0, cur.calcs.1], "cpu_used": c.used, "cpu_waiting": c.waiting,
        "detached": cur.detached.0, "detached_oldest_ms": cur.detached.1.map(|d| d.as_millis() as u64),
        "queues": queues,
    });
    (text, data)
}

/// Переход сторожа по итогу окна (см. шапку). Принимает: ядро, начало простоя (None — Ok), сработавшие правила, снимки
/// окна, окно. Ошибок нет.
pub async fn step(core: &Core, stalled: &mut Option<Instant>, hits: &[Hit], (prev, cur): (&Pulse, &Pulse), n: Duration) {
    let deps = &core.inner.deps;
    if hits.is_empty() {
        if let Some(since) = stalled.take() {
            let text = format!("Расчёты снова идут: простой {} с", since.elapsed().as_secs());
            let data = json!({"idle_s": since.elapsed().as_secs()});
            deps.log(Level::Info, CODE_RESUMED, None, text.clone(), Some(data)).await;
            deps.notify(CODE_RESUMED, None, &text).await;
        }
        return;
    }
    let (nums, mut data) = numbers(prev, cur);
    let rules: Vec<String> = hits.iter().map(rule_text).collect();
    data["rules"] = json!(rules);
    if stalled.is_none() {
        // Начало простоя — начало окна, в котором правило сработало.
        *stalled = Some(Instant::now().checked_sub(n).unwrap_or_else(Instant::now));
        let text = format!(
            "Расчёты встали (окно {} с): {}. {nums}. Бот будит ожидания каждое окно (места не выдаёт)",
            n.as_secs(),
            rules.join("; ")
        );
        deps.log(Level::Warn, CODE_STALLED, None, text.clone(), Some(data.clone())).await;
        deps.notify(CODE_STALLED, None, &text).await;
    }
    // И7: пинок каждое окно простоя — только пробуждения.
    cpu_budget::kick_all();
    wait_board::ring_all();
    let text = format!("Пинок ожиданий: места счёта и очереди узлов перепроверены; {nums}");
    deps.log(Level::Info, "core.calc_kick", None, text, Some(data)).await;
}
