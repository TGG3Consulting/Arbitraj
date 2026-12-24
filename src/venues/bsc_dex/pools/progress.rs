//! Файл: venues/bsc_dex/pools/progress.rs
//! Что делает: сигналы слушателей пулов для проверок и журнала одной подписки на рынок:
//! - «пул готов»: пул стал достоверным (прочитан, перечитан; аудит f9c83908, п. 6 — и возврат достоверности false → true:
//!   restored — reload.rs put_new, listen_log.rs on_log, depth_sync.rs thaw, fusion_head.rs) — монеты, ждущие пула, проверяются сразу, а не через
//!   tax.recheck_interval_s; ждущие своих пулов (pools/loading.rs) — тоже (решение 63: общей «стартовой загрузки»,
//!   которую ждал первый проход налогов, больше нет — её заменило ожидание пулов каждой монеты);
//! - «пул снова не пуст»: пустой пул (quote/emptiness.rs) получил ликвидность — сверка с квотером только его, сразу;
//!   решение 335 — тем же путём пул с перемеренным влиянием крючка и стороной на паузе (requote, check/cycle.rs);
//! - журнал без спама: одна запись на вид причины (числа в тексте — блоки, адреса — не делают причину новой);
//!   reason_key — та же «причина без цифр» для записи только при смене состояния (check/quoter_cycle.rs и др.);
//! - решение 639: причина, общая для тысяч пулов (tenfold), — на 1-й, 10-й, 100-й … случай, со счётом: адрес токена в тексте
//!   не делает причину новой (without_addresses);
//! - решение 313: счётчик событий пулов, потерянных при полном канале ядра (lost_events.rs).
//!
//! Кто вызывает: pools/market.rs (создаёт счётчик), pools/listen.rs, pools/listen_log.rs, pools/reload.rs, pools/depth_sync.rs,
//! pools/fusion_head.rs (сигналят), check/cycle.rs (ждёт).
//! От чего зависит: ctx.rs.
//! Настройки: нет.

use std::collections::{HashMap, HashSet};

use crate::core::types::PoolRef;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Сигналы одной подписки. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Signals {
    /// Пул стал достоверным.
    pub ready: Arc<Notify>,
    seen: Arc<Mutex<HashSet<String>>>,
    /// Решение 639: сколько раз встретилась причина (tenfold).
    counts: Arc<Mutex<HashMap<String, u64>>>,
    /// Пустые пулы, снова получившие ликвидность, и сигнал о них.
    refilled: Arc<Mutex<HashSet<PoolRef>>>,
    pub refill: Arc<Notify>,
    /// Связь слушателей с узлом WS (link.rs).
    pub link: Arc<Mutex<super::link::State>>,
    /// Решение 313: события пулов, потерянные при полном канале ядра (lost_events.rs).
    pub lost: super::lost_events::Lost,
}

impl Signals {
    /// Пул стал достоверным. Ошибок нет.
    pub fn pool_ready(&self) {
        self.ready.notify_waiters();
    }

    /// Аудит f9c83908 (п. 6): «пул готов» и при ВОЗВРАТЕ достоверности, а не только при первом чтении: пул был
    /// недостоверен (или его не было в реестре) и стал достоверен — сигнал. Принимает: достоверность до (None — записи
    /// не было), после. Ошибок нет.
    pub fn restored(&self, was: Option<bool>, now: bool) {
        if now && was != Some(true) {
            self.pool_ready();
        }
    }

    /// Пустой пул снова не пуст: сверить его с квотером сразу. Ошибок нет.
    pub fn refilled(&self, r: PoolRef) {
        self.refilled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(r);
        self.refill.notify_waiters();
    }

    /// Решение 335 (в) (с «335 (В1)» — всегда): влияние крючка пула перемерено, а сторона пула на паузе сверки —
    /// сверить пул с квотером сразу, тем же путём, что пул, снова получивший ликвидность (check/quoter_cycle.rs). Сигнал
    /// — notify_one: цикл сверки, занятый проходом, получит его на следующем ожидании (разрешение хранится), пул не
    /// ждёт полного прохода dex.quoter_check_s. Принимает: пул. Ошибок нет.
    pub fn requote(&self, r: PoolRef) {
        self.refilled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(r);
        self.refill.notify_one();
    }

    /// Забирает пулы, снова получившие ликвидность (и пулы на сверку сразу — requote). Ошибок нет.
    pub fn take_refilled(&self) -> Vec<PoolRef> {
        let mut set = self.refilled.lock().unwrap_or_else(|p| p.into_inner());
        set.drain().collect()
    }

    /// Запись в журнал, если такой вид причины ещё не записан (цифры в тексте не учитываются). Ошибок нет.
    pub async fn once(&self, ctx: &Ctx, level: Level, kind: &str, msg: String) {
        let key = reason_key(&format!("{kind}:{msg}"));
        let fresh = self
            .seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key);
        if fresh {
            ctx.log(level, kind, msg, None).await;
        }
    }

    /// Решение 639: +1 к счёту причины `why` (без цифр и адресов). Возвращает: который это случай, если о нём пора писать —
    /// первый, десятый, сотый и так далее; иначе None. Ошибок нет.
    pub fn tenfold(&self, why: &str) -> Option<u64> {
        let mut m = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        let n = m.entry(reason_key(&without_addresses(why))).or_default();
        *n += 1;
        (10u64.pow(n.ilog10()) == *n).then_some(*n)
    }
}

/// Решение 639: текст без адресов и хешей «0x…». Ошибок нет.
pub fn without_addresses(s: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(s.len()), s);
    while let Some(i) = rest.find("0x") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..].trim_start_matches(|c: char| c.is_ascii_hexdigit());
    }
    out.push_str(rest);
    out
}

/// Вид причины: текст без цифр (блоки, суммы, проценты не делают причину новой). Ошибок нет.
pub fn reason_key(s: &str) -> String {
    s.chars().filter(|c| !c.is_ascii_digit()).collect()
}
