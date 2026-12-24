//! Файл: core/cash_return_state/rounds.rs
//! Что делает: решение 624 — круги вопросов о выводах возврата USDT, прерванных перезапуском:
//! - до срока — шаг risk.outcome_poll_s отправителя (не задан — venue.status_poll_ms), срок — больший из transfer.max_time_s
//!   получателя и risk.outcome_max_s отправителя. Срок идёт, только пока площадка отвечает (search.rs Wait.counts): до загрузки
//!   справочника и ввода пароля он стоит;
//! - срок вышел — «не доказано» (часть получает кнопку), а вопросы продолжаются раз в круг сверки
//!   (ledger.reconcile_interval_s), пока часть не решил человек и вывод не старше 90 дней — глубже историю выводов не отдают.
//!
//! Кто вызывает: restart.rs. От чего зависит: search.rs, silence.rs, restart.rs (open), reject_shape.rs, settings.

use std::time::{Duration, Instant};

use chrono::Utc;

use crate::core::engine::Core;
use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::late::silence::Watch;
use super::restart::open;
use super::search::{Found, Lost, ask};

/// Глубина истории выводов (MEXC withdraw/history: «can query 90 days data at most»).
const DEPTH_DAYS: i64 = 90;

struct Item {
    lost: Lost,
    due: Instant,
    /// Сколько срока прошло и когда площадка ответила в прошлый раз (None — прошлый вопрос до неё не дошёл).
    spent: Duration,
    heard: Option<Instant>,
    last: String,
    /// Срок вышел: спрашиваем редко.
    slow: bool,
}

/// Выводы, о которых ещё спрашивать.
pub struct Rounds {
    left: Vec<Item>,
    /// Тревога «не выяснены за срок» и просьба ввести пароль.
    pub(super) watch: Watch,
}

impl Rounds {
    /// Принимает: новые выводы и те, чей срок вышел ещё до перезапуска; чьего ответа ждём (silence.rs).
    pub(super) fn new(fresh: Vec<Lost>, slow: Vec<Lost>, watch: Watch) -> Self {
        let item = |slow: bool| {
            move |lost| Item { lost, due: Instant::now(), spent: Duration::ZERO, heard: None, last: String::new(), slow }
        };
        let left = fresh.into_iter().map(item(false)).chain(slow.into_iter().map(item(true))).collect();
        Self { left, watch }
    }

    /// Следующий круг: о каждом выводе, чьё время подошло, — один вопрос. Возвращает: выясненные (может быть пусто); None —
    /// спрашивать не о чем.
    pub async fn next(&mut self, core: &Core) -> Option<Vec<(Lost, Found)>> {
        let due = self.left.iter().map(|x| x.due).min()?;
        tokio::time::sleep_until(due.into()).await;
        let start = Instant::now();
        self.watch.round(core);
        let mut out = vec![];
        // Спрошенные в этом круге и шаг до следующего вопроса.
        let mut again: Vec<(Item, Duration)> = vec![];
        for mut x in std::mem::take(&mut self.left) {
            if x.due > start {
                self.left.push(x);
                continue;
            }
            // Часть уже решил человек или другая попытка.
            if !open(core, &x.lost) {
                continue;
            }
            let got = Box::pin(ask(core, &mut x.lost)).await;
            match got {
                Ok(f) => out.push((x.lost, f)),
                Err(w) => {
                    self.watch.saw(&x.lost.relay, &w);
                    if crate::core::reject_shape::changed(&mut x.last, &w.why, false) {
                        let text = format!("Перевод {}: дошёл ли после перезапуска, пока не выяснено — {}", x.lost.relay, w.why);
                        core.inner.deps.log(Level::Info, "core.usdt_return", Some(&x.lost.from.0), text, None).await;
                    }
                    let now = Instant::now();
                    if let (true, Some(was)) = (w.counts, x.heard) {
                        x.spent += now - was;
                    }
                    x.heard = w.counts.then_some(now);
                    if !x.slow {
                        if let Some((step, _)) = terms(core, &x.lost).filter(|(_, max)| !w.never && x.spent < *max) {
                            again.push((x, step));
                            continue;
                        }
                        out.push((x.lost.clone(), Found::Unknown(w.why)));
                        x.slow = true;
                    }
                    if let Some(step) = rare(core, &x.lost).filter(|_| !w.never) {
                        again.push((x, step));
                    }
                }
            }
        }
        // Срок — один на круг, от его конца: спрошенные вместе спрашиваются вместе и дальше, итог — одной сводкой.
        let end = Instant::now();
        self.left.extend(again.into_iter().map(|(x, step)| Item { due: end + step, ..x }));
        Some(out)
    }
}

/// Шаг и срок поиска (см. шапку). None — не заданы.
fn terms(core: &Core, x: &Lost) -> Option<(Duration, Duration)> {
    let int = |name: &str, v: &VenueId, coin: Option<&str>| {
        core.inner.deps.settings.integer(name, At { venue: Some(&v.0), coin }).ok()
    };
    let poll = int("risk.outcome_poll_s", &x.from, None).map(Duration::from_secs);
    let step = poll.or_else(|| int("venue.status_poll_ms", &x.from, None).map(Duration::from_millis))?;
    let coin = x.clue.coins.as_ref().map(|c| crate::core::coin_key::scope_id(&c.0));
    let max = int("transfer.max_time_s", &x.to, coin.as_deref()).max(int("risk.outcome_max_s", &x.from, None))?;
    Some((step, Duration::from_secs(max)))
}

/// Шаг после срока. None — сверка не задана или вывод старше глубины истории.
fn rare(core: &Core, x: &Lost) -> Option<Duration> {
    let secs = core.inner.deps.settings.integer("ledger.reconcile_interval_s", At::default()).ok()?;
    ((Utc::now() - x.at()).num_days() < DEPTH_DAYS).then(|| Duration::from_secs(secs))
}
