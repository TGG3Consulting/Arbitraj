//! Файл: core/signal_timeout_log.rs
//! Что делает: решение 582 (часть D) — конец прохода монеты под сроком: отложенные направления — в память следующего
//! прохода (evaluate_order.rs store), запись журнала core.signal_timeout по площадке (Warn): монета, срок
//! profit.calc_timeout_ms, сколько направлений отложено («не начато», «срезано или ждёт живую котировку»), сколько
//! отвязанных котировок DEX живо и возраст старейшей. Строка — через память повторов ядра (reject_log.rs, ключ
//! «signal_timeout:<площадка>», один владелец ключа): одна строка на вид текста, повторы — счётчиком и временем
//! последнего (journal.repeat_flush_ms). Закрытие (Н7) — на проходе с посчитанными направлениями площадки и без
//! отложенных по ней, если последний отказ по сроку по этой площадке был не меньше T назад: проходы идут по монетам
//! вперемешку, без этой выдержки строка закрывалась бы и открывалась на каждой соседней монете. Площадка строки —
//! DEX-сторона направления (биржа ↔ биржа — площадка покупки).
//! Решение 582 (E): посчитано и отложено по площадке и монета — сторожу расчётов (calc_pulse.rs dirs, правило R4).
//! Б1 критики реализации (суд): core.signal_timeout — только журнал, без уведомления в Telegram (строка открывается
//! заново через T без отказов — при чередовании медленных и чистых монет уведомление шло бы каждые ~T); простой
//! целиком ловит сторож (R4 → core.calc_stalled, одно на простой).
//! Кто вызывает: core/evaluate.rs (finish — после цикла направлений).
//! От чего зависит: core/{evaluate_order, signal_deadline, reject_log, reject_shape, candidates (flush_every), engine}.rs,
//! gateway (виды площадок), storage/journal.
//! Настройки: profit.calc_timeout_ms (передаёт вызывающий), journal.repeat_flush_ms (через candidates::flush_every).

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;

use crate::core::types::{Asset, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::engine::{Core, rd};
use super::evaluate_order::{self, Pass};
use super::reject_log::Note;
use super::signal_deadline;

/// Вид записи журнала.
pub const KIND: &str = "core.signal_timeout";

/// Последний отказ по сроку: (ядро, id площадки) → когда.
type Last = HashMap<(usize, String), Instant>;

static LAST: LazyLock<Mutex<Last>> = LazyLock::new(Default::default);

/// Замок «последнего отказа». Ошибок нет.
fn last() -> MutexGuard<'static, Last> {
    LAST.lock().unwrap_or_else(|p| p.into_inner())
}

/// Площадка строки направления (id): DEX-сторона, иначе площадка покупки. Ошибок нет.
pub fn venue_of(core: &Core, d: &Direction) -> String {
    let kinds = rd(&core.inner.kinds);
    let dex = |v: &VenueId| kinds.iter().any(|(id, k)| id == v && *k == VenueKind::Dex);
    [&d.buy_on, &d.sell_on]
        .into_iter()
        .find(|v| dex(v))
        .unwrap_or(&d.buy_on)
        .0
        .clone()
}

/// Конец прохода (см. шапку). Принимает: ядро, монету, итог прохода, срок T (None — прохода без срока: только память).
/// Ошибок нет.
pub(super) async fn finish(core: &Core, asset: &Asset, pass: Pass, limit: Option<Duration>) {
    let owner = signal_deadline::owner(core);
    let mut late: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for d in &pass.not_started {
        late.entry(venue_of(core, d)).or_default().0 += 1;
    }
    for d in &pass.cut {
        late.entry(venue_of(core, d)).or_default().1 += 1;
    }
    let mut ready: BTreeMap<String, usize> = BTreeMap::new();
    for d in &pass.ready {
        *ready.entry(venue_of(core, d)).or_default() += 1;
    }
    // Решение 582 (E): посчитано и отложено по площадке — сторожу расчётов (правило R4).
    super::calc_pulse::dirs(&asset.ticker, &ready, &late);
    evaluate_order::store(owner, asset, pass.into_left());
    let Some(t) = limit else {
        return;
    };
    let now = Instant::now();
    for (v, (ns, cut)) in &late {
        last().insert((owner, v.clone()), now);
        note(core, asset, v, (*ns, *cut), t).await;
    }
    for v in ready.keys().filter(|v| !late.contains_key(*v)) {
        let due = {
            let mut m = last();
            let due = m.get(&(owner, v.clone())).is_some_and(|at| now.saturating_duration_since(*at) >= t);
            if due {
                m.remove(&(owner, v.clone()));
            }
            due
        };
        if due {
            let key = format!("signal_timeout:{v}");
            core.inner.last_reject.close(&core.inner.deps.journal, &key).await;
        }
    }
}

/// Строка core.signal_timeout площадки. Принимает: ядро, монету, площадку, (не начато, срезано или жива), срок.
/// Ошибок нет.
async fn note(core: &Core, asset: &Asset, v: &str, (ns, cut): (usize, usize), t: Duration) {
    let (alive, oldest) = signal_deadline::detached();
    let oldest_s = oldest.map_or(0.0, |d| d.as_secs_f64());
    let base = format!(
        "пересчёт монеты не уложился в срок profit.calc_timeout_ms {} мс — отложено направлений {} (не начато {ns}, \
         срезано или ждут живую котировку DEX {cut}); отвязанных котировок DEX живо {alive}, старейшая {oldest_s:.1} с. \
         Сигнал, «держится», эпизоды и дозревание не тронуты — эти направления первыми в следующем проходе",
        t.as_millis(),
        ns + cut
    );
    let data = json!({
        "coin": asset.ticker, "limit_ms": t.as_millis() as u64, "not_started": ns, "cut": cut,
        "detached_alive": alive, "detached_oldest_ms": oldest.map(|d| d.as_millis() as u64),
    });
    // Вид — без монеты: проходы идут по монетам вперемешку, монета в виде давала бы новую строку на каждую.
    let shape = super::reject_shape::shape(&base);
    let text = format!("{}: {base}", asset.ticker);
    let n = Note {
        level: Level::Warn,
        kind: KIND,
        venue: Some(v),
        exact: shape.clone(),
        shape,
        message: text,
        data: Some(data),
    };
    let key = format!("signal_timeout:{v}");
    let every = super::candidates::flush_every(core);
    core.inner.last_reject.note(&core.inner.deps.journal, &key, n, every).await;
}
