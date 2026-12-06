//! Файл: venues/bsc_dex/node/queue_report.rs
//! Что делает: сводка нагрузки очереди узла за период (решение 503): по каждому классу — спрос и выдача (вызовов в
//! секунду), ожидание места (среднее и наибольшее), плюс текущий темп и здоровье узла. Раз в bsc.node_queue_report_ms
//! node/pace.rs пишет её в журнал одной записью на площадку (вид node.queue_load) — счётчики в памяти, без запросов.
//! Кто вызывает: node/queue.rs (учёт), node/pace.rs (снимок и запись).
//! От чего зависит: node/queue_demand.rs (классы), node/pace_adapt.rs (темп), serde_json, tokio (время).
//! Настройки: нет своих.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::pace_adapt::Rate;
use super::queue_demand::{CLASSES, idx};
use crate::gateway::urgency::Urgency;

/// Счётчики периода.
#[derive(Debug, Default)]
pub struct Counters {
    since: Option<Instant>,
    demand: [f64; 5],
    given: [f64; 5],
    wait_sum: [Duration; 5],
    wait_n: [u64; 5],
    wait_max: [Duration; 5],
}

impl Counters {
    /// Пришёл запрос класса на `w` вызовов. Ошибок нет.
    pub fn arrive(&mut self, c: Urgency, w: f64) {
        self.demand[idx(c)] += w;
    }

    /// Место отдано: класс, вызовов, сколько ждал. Ошибок нет.
    pub fn grant(&mut self, c: Urgency, w: f64, wait: Duration) {
        let i = idx(c);
        self.given[i] += w;
        self.wait_sum[i] += wait;
        self.wait_n[i] += 1;
        self.wait_max[i] = self.wait_max[i].max(wait);
    }

    /// Снимок за истёкший период и сброс. Принимает: период, сейчас, темп. Возвращает: (текст, данные) или None —
    /// период не истёк (первый вызов только начинает период). Ошибок нет.
    pub fn due(&mut self, every: Duration, now: Instant, rate: &Rate) -> Option<(String, Value)> {
        let since = *self.since.get_or_insert(now);
        let span = now.saturating_duration_since(since);
        if span < every || span.is_zero() {
            return None;
        }
        let secs = span.as_secs_f64();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mut parts = vec![];
        let mut classes = serde_json::Map::new();
        for c in CLASSES {
            let i = idx(c);
            let avg = if self.wait_n[i] > 0 { ms(self.wait_sum[i]) / self.wait_n[i] as f64 } else { 0.0 };
            let (d, g, mx) = (self.demand[i] / secs, self.given[i] / secs, ms(self.wait_max[i]));
            parts.push(format!(
                "{c:?}: спрос {d:.0}/с, выдано {g:.0}/с, ожидание ср. {avg:.1} мс, макс. {mx:.1} мс"
            ));
            classes.insert(
                format!("{c:?}"),
                json!({"demand_cps": d, "given_cps": g, "wait_avg_ms": avg, "wait_max_ms": mx}),
            );
        }
        let mode = if rate.dynamic().is_some() { "динамический" } else { "фиксированный" };
        let health = match rate.healthy {
            Some(true) => "здоров",
            Some(false) => "нездоров",
            None => "нет замера",
        };
        let lat = rate.last_latency.map(ms);
        let text = format!(
            "Темп узла {:.0} вызовов/с ({mode}); узел: {health} (ответ ср. {} мс, возраст головы {} мс); {}",
            rate.cur,
            lat.map_or("—".into(), |v| format!("{v:.1}")),
            rate.last_age.map_or("—".into(), |v| v.to_string()),
            parts.join("; ")
        );
        let data = json!({
            "period_s": secs, "rps": rate.cur, "dynamic": rate.dynamic().is_some(),
            "healthy": rate.healthy, "latency_avg_ms": lat, "head_age_ms": rate.last_age, "classes": classes,
        });
        *self = Counters { since: Some(now), ..Default::default() };
        Some((text, data))
    }
}
