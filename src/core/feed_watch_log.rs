//! Файл: core/feed_watch_log.rs
//! Что делает: дополнение к решениям 202/213 (Тигран 10.11: согласовано) — журнал видимости сторожа пар для всех бирж:
//! по журналу видно, что сторож площадки жив и что он решил по каждой паре. Три вида строк:
//! - «Сторож пар работает» — один раз, когда сторож площадки включился (все настройки решения 202 заданы): соединений,
//!   пар, режим подтверждения тихих пар, задана ли частота сводки; пишется всегда, без настройки;
//! - сводка прохода — не чаще venue.feed_watch_log_ms на площадку: пары свежие / молчат и что о них решено (тихая
//!   подтверждена, книга не менялась с переподписки, кадры потеряны, проверка не удалась, без подтверждения, в кругах
//!   переподписки), сколько переподписок, оживших пар и переподключений с прошлой сводки; не задана — сводки нет;
//! - строка решения по паре (мёртвая — переподписка, тихая подтверждена, книга не менялась, кадры потеряны, проверка не
//!   удалась, ожила): venue.feed_watch_log_ms не задана — как раньше (при смене состояния пары, переподписка — первая
//!   попытка круга, ожила — каждый раз); задана — одна строка вида решения по паре не чаще раза в столько мс
//!   (повторы того же решения тоже видны, но не засоряют журнал).
//!
//! Решение 367 (t163, ревью Н2): в сводке — сколько проверок отложено пустым ведром и что дали проверки пар, нужных
//! торговле (подтверждены, первое «книга новее» с повторной сверкой, кадры потеряны) — с прошлой сводки.
//!
//! Решение 383 (t169): «тихие подтверждены» — только пары с ДЕЙСТВУЮЩИМ подтверждением (срок не истёк); последний
//! ответ «книга та же» с истёкшим сроком — отдельно, «подтверждение истекло» (раньше они считались подтверждёнными,
//! и число не показывало нехватку ведра); ранние проверки из остатка ведра (пары, не нужные торговле) — отдельный счётчик.
//!
//! Чистая логика без ввода-вывода; пишет core/feed_watch_act.rs (строки пар) и core/feed_watch.rs (сводка).
//! Кто вызывает: core/feed_watch.rs, core/feed_watch_act.rs.
//! От чего зависит: gateway/feed_health.rs, feed_watch_logic.rs (Cfg, State), feed_confirm.rs (QuietCfg, Told),
//! feed_watch_action.rs (Action).
//! Настройки: venue.feed_watch_log_ms (по площадке; читает feed_watch.rs; значения по умолчанию нет).

use std::collections::HashMap;

use crate::core::types::Pair;
use crate::gateway::feed_health::{self, FeedHealth, On};

use super::feed_confirm::{QuietCfg, Told};
use super::feed_watch_action::Action;
use super::feed_watch_logic::{Cfg, State};

/// Частота строк журнала сторожа одной площадки и счётчики с прошлой сводки.
#[derive(Debug, Default)]
pub struct LogGate {
    /// venue.feed_watch_log_ms; None — не задана.
    pub every: Option<i64>,
    /// (соединение, пара, вид решения) → когда строка писалась (unix мс).
    last: HashMap<(String, On, &'static str), i64>,
    summary_at: Option<i64>,
    resubs: usize,
    recovered: usize,
    reconnects: usize,
    rest_answers: usize,
    rest_spread_ms: i64,
    rest_queue_ms: i64,
    announced: bool,
    /// Решение 367 (ревью Н2): счётчики сторожа на прошлой сводке — в строке прирост с неё.
    prev: super::feed_confirm_queue::Stats,
}

impl LogGate {
    /// Задержки REST с прошлой сводки: от первого ответа до данного в одном проходе
    /// (именно столько первый ждал бы общего барьера) и от получения до начала проверки.
    pub fn rest_answer(&mut self, spread_ms: i64, queue_ms: i64) {
        self.rest_answers += 1;
        self.rest_spread_ms = self.rest_spread_ms.max(spread_ms);
        self.rest_queue_ms = self.rest_queue_ms.max(queue_ms);
    }

    /// Писать ли строку решения по паре. Принимает: соединение, пару, вид решения, прежнее правило (смена состояния,
    /// первая попытка круга), сейчас (unix мс). Возвращает: true — писать. Ошибок нет.
    pub fn pair(
        &mut self,
        conn: &str,
        pair: &Pair,
        kind: &'static str,
        changed: bool,
        now: i64,
    ) -> bool {
        let Some(every) = self.every else {
            return changed;
        };
        let key = (conn.to_string(), feed_health::on(pair), kind);
        if self.last.get(&key).is_some_and(|&t| now - t < every) {
            return false;
        }
        self.last.insert(key, now);
        true
    }

    /// Учесть действие в счётчиках сводки. Ошибок нет.
    pub fn count(&mut self, a: &Action) {
        match a {
            Action::Resub { .. } => self.resubs += 1,
            Action::Recovered { .. } => self.recovered += 1,
            Action::Reconnect { .. } => self.reconnects += 1,
            _ => {}
        }
    }

    /// Сторож площадки выключен (настройка не задана) — при включении снова строка «работает». Ошибок нет.
    pub fn off(&mut self) {
        self.announced = false;
    }

    /// Строка «Сторож пар работает» — один раз после включения. Ошибок нет.
    pub fn announce(&mut self, h: &FeedHealth, c: &Cfg) -> Option<String> {
        if self.announced {
            return None;
        }
        self.announced = true;
        let pairs: usize = h.conns.iter().map(|k| k.pairs.len()).sum();
        let every = match self.every {
            Some(ms) => format!("сводка — не чаще раза в {ms} мс (venue.feed_watch_log_ms)"),
            None => "сводки нет: venue.feed_watch_log_ms не задана (строки по парам — при смене состояния)".into(),
        };
        Some(format!(
            "Сторож пар работает: соединений {}, пар {pairs}; {}; {every}",
            h.conns.len(),
            mode(h, c)
        ))
    }

    /// Сводка прохода — не чаще venue.feed_watch_log_ms. Принимает: снимок свежести, сейчас, настройки, состояние.
    /// Возвращает: текст строки или None (не пора / частота не задана). Счётчики обнуляются. Ошибок нет.
    pub fn summary(&mut self, h: &FeedHealth, now: i64, c: &Cfg, st: &State) -> Option<String> {
        let every = self.every?;
        if self.summary_at.is_some_and(|t| now - t < every) {
            return None;
        }
        self.summary_at = Some(now);
        let dead_after = c.book_stale_ms * c.dead_mult;
        let mut n = [0usize; 10];
        for k in &h.conns {
            n[0] += 1;
            n[1] += usize::from(k.alive_ms.is_some_and(|a| now - a <= c.live_ms));
            for p in &k.pairs {
                let key = (k.conn.clone(), p.on());
                if p.last_ms.is_some_and(|l| now - l <= dead_after) {
                    n[2] += 1;
                    continue;
                }
                n[3] += 1;
                let cs = st.checks.get(&key);
                n[4 + match cs.and_then(|s| s.told.as_ref()) {
                    Some(Told::Quiet) if cs.is_some_and(|s| s.until_ms > now) => 0,
                    Some(Told::Quiet) => 5,
                    Some(Told::Unchanged) => 1,
                    Some(Told::Lost) => 2,
                    Some(Told::Failed(_) | Told::NoConfirm) => 3,
                    None => 4,
                }] += 1;
            }
        }
        let busy = st.pairs.values().filter(|s| s.busy()).count();
        let line = format!(
            "Сторож пар: соединений {} (живых {}), свежих пар {}, молчат {} — тихие подтверждены {}, подтверждение \
             истекло (ждут проверки) {}, книга не менялась с переподписки {}, кадры потеряны {}, без подтверждения \
             или проверка не удалась {}, ещё не решено {}; в кругах \
             переподписки (попытки или пауза) {busy}. С прошлой сводки: переподписок {}, ожили {}, переподключений {}",
            n[0],
            n[1],
            n[2],
            n[3],
            n[4],
            n[9],
            n[5],
            n[6],
            n[7],
            n[8],
            self.resubs,
            self.recovered,
            self.reconnects
        );
        (self.resubs, self.recovered, self.reconnects) = (0, 0, 0);
        // Решение 367 (ревью Н2): хватает ли ведра и что дают проверки пар, нужных торговле.
        let (s, p) = (st.stats, self.prev);
        self.prev = s;
        let rest = format!(
            "ответов REST {}, максимум от первого до последнего в одном проходе {} мс, максимум ожидания начала обработки готового ответа {} мс",
            self.rest_answers, self.rest_spread_ms, self.rest_queue_ms
        );
        (self.rest_answers, self.rest_spread_ms, self.rest_queue_ms) = (0, 0, 0);
        Some(format!(
            "{line}; отложено ведром {}; проверок нужных торговле пар {} — подтверждены {}, «книга новее» впервые (повторная \
             сверка без переподписки) {}, кадры потеряны {}; ранних проверок из остатка ведра {}; {rest}",
            s.deferred - p.deferred,
            s.early_checks - p.early_checks,
            s.early_confirmed - p.early_confirmed,
            s.early_suspect - p.early_suspect,
            s.early_lost - p.early_lost,
            s.spare_checks - p.spare_checks
        ))
    }
}

/// Режим подтверждения тихих пар площадки словами (решение 213). Ошибок нет.
fn mode(h: &FeedHealth, c: &Cfg) -> String {
    let base = match (&c.quiet, h.confirm) {
        (QuietCfg::Confirm { min_ms, max_per_s }, true) => format!(
            "тихие пары подтверждаются по REST (не чаще раза в {min_ms} мс на пару, до {max_per_s} запросов/с)"
        ),
        (QuietCfg::Off(why), true) => format!("подтверждение тихих пар по REST выключено: {why}"),
        (_, false) => "адаптер не подтверждает стакан по REST".into(),
    };
    if h.scheduled {
        format!("{base}; кадры по расписанию — тишина без подтверждения = мёртвая подписка")
    } else {
        base
    }
}
