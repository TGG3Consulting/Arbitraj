//! Файл: core/feed_watch_logic.rs
//! Что делает: решение 202 (Тигран, 06.11.2026) — чистая логика сторожа пар: по снимку свежести соединений площадки
//! (gateway/feed_health.rs), настройкам и монетам идущих сделок решает, какую пару переподписать, какое соединение
//! (пачку) переподключить, о чём сообщить. Без ожиданий и ввода-вывода — проверяется тестами (feed_watch_tests.rs).
//! Правила:
//! - мёртвая пара: соединение живо (кадр соединения не старше feed.stale_after_ms) и прогрев прошёл, а кадра пары нет
//!   дольше venue.book_stale_ms × venue.pair_dead_mult (от последнего кадра; кадров не было — от (пере)подписки);
//! - прогрев venue.feed_warmup_ms после начала сессии соединения и после (пере)подписки пары — пара не мёртвая;
//! - по паре: venue.pair_resub_attempts попыток с интервалом venue.pair_resub_interval_ms; не ожила — пауза
//!   venue.pair_resub_pause_ms, снова попытки, по кругу; ожила (свежий кадр) — счётчики сброшены;
//! - пачка: мёртвых пар (после двух неудачных кругов; где переподписки одной пары нет — сразу) больше
//!   venue.conn_dead_pct % пар соединения и нет идущей сделки по паре этого соединения — переподключить только его;
//!   не чаще venue.conn_reconnect_min_ms, не больше venue.conn_reconnect_max_per_hour за час, сверх — «нужен человек».
//!
//! Решение 213 (Тигран, 07.11.2026: «тишина пары ≠ смерть») — что делать с молчащей по порогу парой, решает режим:
//! - адаптер умеет подтверждать по REST (FeedHealth.confirm) и заданы venue.quiet_confirm_* — спросить биржу
//!   (Action::Check, feed_confirm.rs): книга не менялась — тихая, подтверждена; новее — кадры потеряны → круги
//!   переподписки как выше (после паузы круга — снова проверка, а не новый круг вслепую);
//! - иначе, если по документации кадры идут по расписанию (FeedHealth.scheduled) — как в решении 202;
//! - иначе — только журнал (раз на пару), не переподписывать вслепую.
//!
//! t163 (решение 367, для всех бирж; доработка по ревью Н2): в режиме подтверждения пару, НУЖНУЮ торговле (State.needed
//! и монеты идущих сделок), спрашивают раньше — когда она станет устаревшей для котировки до следующего прохода (тишина
//! больше venue.book_stale_ms − venue.pair_resub_interval_ms); остальные тихие пары — как до правки (после
//! book_stale_ms × pair_dead_mult). Раньше нужная пара, молчащая между book_stale_ms и book_stale_ms × pair_dead_mult
//! (книга не менялась — биржа не шлёт кадр), стояла в отказе «кадра стакана пары нет». Запросы прохода делит ведро по
//! сроку ожидания (feed_confirm_queue.rs: приоритет нужных, без бесконечного голодания). Срок проверки пары
//! сбрасывается, только когда ПОСЛЕ неё пришёл новый кадр.
//!
//! Решение 383 (t169): порог ранней проверки и срок подтверждения — по замеренному запасу хода (от начала прошлого
//! прохода до применения ответов, State::note_answers), а не по venue.pair_resub_interval_ms; ранняя проверка пар, не
//! нужных торговле, — из остатка ведра (feed_confirm_queue.rs Kind::Spare); кадр после проверки снимает и запомненный
//! срок подтверждения.
//!
//! Кто вызывает: core/feed_watch.rs. Шаг по пачке — feed_watch_conn.rs; подтверждение — feed_confirm.rs.
//! От чего зависит: gateway/feed_health.rs, feed_confirm.rs, feed_watch_action.rs (действия).
//! Настройки: значения приходят в Cfg (читает feed_watch.rs).

use std::collections::{HashMap, HashSet};

use crate::core::types::Pair;
use crate::gateway::feed_health::{FeedHealth, On};

use super::feed_confirm::{self as confirm, QuietCfg};
use super::feed_confirm_queue as queue;
pub use super::feed_watch_action::Action;

/// Кругов попыток по паре, после которых пара считается в доле мёртвых пачки — из ТЗ Тиграна («после двух неудачных
/// раундов»), правило, а не порог: число попыток и паузы — настройки.
const ROUNDS_FOR_CONN: u32 = 2;

/// Настройки сторожа площадки (мс, штуки, проценты).
#[derive(Debug, Clone)]
pub struct Cfg {
    pub book_stale_ms: i64,
    pub dead_mult: i64,
    pub live_ms: i64,
    pub warmup_ms: i64,
    pub attempts: u32,
    pub interval_ms: i64,
    pub pause_ms: i64,
    pub dead_pct: i64,
    pub reconnect_min_ms: i64,
    pub reconnect_max_per_hour: usize,
    /// Решение 213: подтверждение тихой пары по REST.
    pub quiet: QuietCfg,
}

/// Что делать с молчащей парой (решение 213).
enum Mode {
    /// Спросить биржу: venue.quiet_confirm_min_ms, venue.quiet_confirm_max_per_s.
    Confirm(i64, i64),
    /// Кадры по расписанию — переподписка (решение 202).
    Resub,
    /// Только журнал — причина.
    Journal(String),
}

/// Режим площадки. Ошибок нет.
fn mode(h: &FeedHealth, c: &Cfg) -> Mode {
    match (&c.quiet, h.confirm) {
        (QuietCfg::Confirm { min_ms, max_per_s }, true) => Mode::Confirm(*min_ms, *max_per_s),
        _ if h.scheduled => Mode::Resub,
        (QuietCfg::Off(why), true) => Mode::Journal(format!("подтверждение по REST выключено: {why}")),
        (_, false) => Mode::Journal(
            "адаптер не подтверждает стакан по REST, а кадры биржи по документации не по расписанию".into(),
        ),
    }
}

#[derive(Debug, Default, Clone)]
pub(super) struct PairSt {
    attempts: u32,
    rounds: u32,
    pub(super) next_at: i64,
}

impl PairSt {
    /// Пара в круге переподписки или в паузе после неудачного круга (для сводки журнала, feed_watch_log.rs).
    /// Ошибок нет.
    pub(super) fn busy(&self) -> bool {
        self.attempts > 0 || self.rounds > 0
    }
}

/// Ключ пары в состоянии сторожа: соединение, пара (тикер площадки и валюта — решение 770).
pub(super) type Key = (String, On);

/// Состояние сторожа одной площадки между проходами.
#[derive(Debug, Default)]
pub struct State {
    pub(super) pairs: HashMap<Key, PairSt>,
    pub(super) conns: HashMap<String, super::feed_watch_conn::ConnSt>,
    /// Решение 213: проверки тихих пар и ведро запросов площадки.
    pub(super) checks: HashMap<Key, confirm::CheckSt>,
    pub(super) bucket: confirm::Bucket,
    /// Решение 367 (ревью Н2): пары площадки, нужные торговле сейчас (сигнал «держится» / «кандидат», очередь
    /// расчёта — core/feed_need.rs; ставит feed_watch.rs перед проходом). Пусто — ранних проверок нет (как до 367),
    /// кроме монет идущих сделок (аргумент deals прохода).
    pub needed: HashSet<On>,
    /// Решение 367 (ревью Н2): счётчики для сводки журнала (отложено ведром, ранние проверки и их исходы).
    pub(super) stats: super::feed_confirm_queue::Stats,
    /// Решение 383: запас хода (мс) — от начала прошлого прохода до применения ответов последнего прохода с
    /// проверками (замер feed_watch.rs, State::note_answers в feed_confirm_queue.rs); None — замера ещё нет (берётся
    /// venue.pair_resub_interval_ms).
    pub(super) lead_ms: Option<i64>,
}

/// Один проход. Принимает: снимок свежести, сейчас (unix мс), настройки, монеты идущих сделок площадки
/// (пара → id сделок), состояние. Возвращает: действия по порядку. Ошибок нет.
pub fn decide(
    h: &FeedHealth,
    now: i64,
    c: &Cfg,
    deals: &HashMap<On, Vec<String>>,
    st: &mut State,
) -> Vec<Action> {
    let mut out = vec![];
    let mut wants: Vec<queue::Want> = vec![];
    let dead_after = c.book_stale_ms * c.dead_mult;
    let present: HashSet<Key> = h
        .conns
        .iter()
        .flat_map(|k| k.pairs.iter().map(|p| (k.conn.clone(), p.on())))
        .collect();
    st.pairs.retain(|k, _| present.contains(k));
    st.checks.retain(|k, _| present.contains(k));
    let mode = mode(h, c);
    let lead = queue::lead(st, c);
    st.conns.retain(|k, _| h.conns.iter().any(|x| &x.conn == k));
    for conn in &h.conns {
        let live = conn.alive_ms.is_some_and(|a| now - a <= c.live_ms);
        let warm = conn.started_ms.is_none_or(|s| now < s + c.warmup_ms);
        if !live || warm {
            continue;
        }
        let mut dead = 0usize;
        let mut quiet_new = vec![];
        for p in &conn.pairs {
            let key = (conn.conn.clone(), p.on());
            let fresh = p.last_ms.is_some_and(|l| now - l <= dead_after);
            // Решение 213 / t163: кадр пришёл после последней проверки — замолчит снова, проверка сразу (ведро позволит),
            // прежний срок не держит; запомненный ответ «кадры потеряны» (дополнение 10.11, feed_rest_ref.rs) к новой
            // тишине не относится.
            if let Some(cs) = st.checks.get_mut(&key)
                && p.last_ms.is_some_and(|l| l > cs.asked_ms)
            {
                cs.next_at = 0;
                cs.lost_ref = None;
                cs.suspect = None;
                cs.sticky = false;
                cs.until_ms = 0;
            }
            // Решение 367 (ревью Н2): пара нужна торговле — ранняя проверка и приоритет в ведре. Повторное ревью t163,
            // Н1: устаревший стакан выбивает направление из «держится» / «кандидат» (сигнал без цены), поэтому пара,
            // ставшая нужной при тишине выше порога ранней проверки, остаётся нужной (sticky), пока биржа не
            // подтвердит книгу или не придёт новый кадр (сброс выше).
            let want_now = st.needed.contains(&key.1) || deals.contains_key(&key.1);
            if want_now && queue::due(p, now, c, lead) {
                let cs = st.checks.entry(key.clone()).or_default();
                if !cs.sticky {
                    cs.sticky = true;
                    // Кадры до этого момента сброса не вызывают — только новые.
                    cs.asked_ms = cs.asked_ms.max(p.last_ms.unwrap_or(0));
                }
            }
            let need = want_now || st.checks.get(&key).is_some_and(|cs| cs.sticky);
            if fresh {
                if st
                    .pairs
                    .remove(&key)
                    .is_some_and(|s| s.attempts > 0 || s.rounds > 0)
                {
                    out.push(Action::Recovered {
                        conn: conn.conn.clone(),
                        pair: p.pair.clone(),
                    });
                }
                // t163 (решение 367): пара нужна торговле и скоро устареет для котировки — спросить биржу заранее (не
                // ждать book_stale_ms × pair_dead_mult). Вне круга переподписки (свежая пара его уже закрыла выше).
                // Решение 383: не нужная торговле — тоже заранее, но из остатка ведра (Kind::Spare).
                let kind = if need {
                    queue::Kind::Need
                } else {
                    queue::Kind::Spare
                };
                if let Mode::Confirm(min_ms, _) = &mode
                    && h.per_pair
                    && queue::due(p, now, c, lead)
                    && let Some(w) = queue::wanted(st, &key, p, now, c, *min_ms, kind)
                {
                    wants.push(w);
                }
                continue;
            }
            if !h.per_pair {
                if dead_pair(p, now, c, dead_after) {
                    dead += 1;
                }
                continue;
            }
            // Идёт круг попыток — следующая по расписанию (venue.pair_resub_interval_ms), пока не придёт кадр;
            // вне круга пара должна снова оказаться мёртвой (после прогрева).
            let in_round = st.pairs.get(&key).is_some_and(|s| s.attempts > 0);
            let silent = dead_pair(p, now, c, dead_after);
            match &mode {
                _ if in_round => round_step(st, &key, &p.pair, now, c, &mut out),
                Mode::Resub if silent => round_step(st, &key, &p.pair, now, c, &mut out),
                Mode::Confirm(min_ms, _) if silent => {
                    let kind = if need {
                        queue::Kind::Need
                    } else {
                        queue::Kind::Plain
                    };
                    wants.extend(queue::wanted(st, &key, p, now, c, *min_ms, kind))
                }
                Mode::Journal(_) if silent && confirm::note_quiet(st, &key) => {
                    quiet_new.push(p.pair.clone())
                }
                _ => {}
            }
            if st
                .pairs
                .get(&key)
                .is_some_and(|s| s.rounds >= ROUNDS_FOR_CONN)
            {
                dead += 1;
            }
        }
        if let (Mode::Journal(why), false) = (&mode, quiet_new.is_empty()) {
            out.push(Action::QuietNoConfirm {
                conn: conn.conn.clone(),
                why: why.clone(),
                pairs: quiet_new,
            });
        }
        super::feed_watch_conn::step(conn, dead, now, c, deals, st, &mut out);
    }
    // Решение 367 (ревью Н2): ведро прохода — по сроку ожидания, нужные торговле — первыми (feed_confirm_queue.rs).
    if let Mode::Confirm(min_ms, per_s) = &mode {
        queue::serve(st, wants, now, *min_ms, *per_s, &mut out);
    }
    out
}

/// Шаг круга переподписки пары (решение 202): очередная попытка по интервалу или конец круга и пауза. Ошибок нет.
fn round_step(st: &mut State, key: &Key, pair: &Pair, now: i64, c: &Cfg, out: &mut Vec<Action>) {
    let s = st.pairs.entry(key.clone()).or_default();
    if now < s.next_at {
        return;
    }
    if s.attempts < c.attempts {
        s.attempts += 1;
        s.next_at = now + c.interval_ms;
        out.push(Action::Resub {
            conn: key.0.clone(),
            pair: pair.clone(),
            attempt: s.attempts,
            round: s.rounds + 1,
        });
    } else {
        s.rounds += 1;
        s.attempts = 0;
        s.next_at = now + c.pause_ms;
    }
}

/// Решение 213: кадры потеряны (ответ биржи) — начать круг переподписки, если пара не в круге и не в паузе.
/// Ошибок нет.
pub(super) fn start_round(
    st: &mut State,
    key: &Key,
    pair: &Pair,
    now: i64,
    c: &Cfg,
    out: &mut Vec<Action>,
) {
    if st.pairs.get(key).is_none_or(|s| s.attempts == 0) {
        round_step(st, key, pair, now, c, out);
    }
}

/// Мёртвая ли пара вне круга попыток: прогрев прошёл и кадра нет дольше порога (от последнего кадра или (пере)подписки —
/// что позже). Ошибок нет.
fn dead_pair(
    p: &crate::gateway::feed_health::PairHealth,
    now: i64,
    c: &Cfg,
    dead_after: i64,
) -> bool {
    if now < p.since_ms + c.warmup_ms {
        return false;
    }
    let from = p.last_ms.unwrap_or(0).max(p.since_ms);
    now - from > dead_after
}
