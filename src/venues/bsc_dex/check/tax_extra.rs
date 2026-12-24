//! Файл: venues/bsc_dex/check/tax_extra.rs
//! Что делает: решение 639 (639-3) — второй цикл налогов вселенной: только монеты ДОБАВОК, пулов ждущих кругов, взятых на
//! проверку между отборами (pools/universe_select_wait.rs). Основной цикл (check/tax_cycle.rs, весь отбор) добавка не трогает:
//! раньше она его останавливала, и ещё не проверенные монеты отбора ждали следующего полного отбора.
//! - своя очередь (Want): монета и когда её попросили. Идущая проверка не обрывается; попросили во время неё — новые монеты
//!   копятся и идут следующими, все сразу. Та же монета попросилась снова — проверяется ещё раз (у неё новый пул);
//! - монету, которую после просьбы успел проверить основной цикл, второй раз не пробуем;
//! - ждущие пула или ленты — сразу по тому же сигналу «пул готов», что у основного цикла, и по тем же правилам
//!   (check/tax_wait.rs due_now, due_lag; решение 641); состояние смотрится на каждом шаге, сигнал во время проверки не теряется;
//! - все ждущие, в том числе сбоя узла, — снова через tax.retry_s; не задана — только по сигналу. Ждущие
//!   настройки или пароля — только основной цикл: он узнаёт об их появлении. Основной цикл начат заново со всем отбором —
//!   повтор ждущих тоже его (handed);
//! - проверенные монеты — в очередь проб пулов через исполнитель, как у основного.
//!
//! Проба, итог и событие ядру — те же, что у основного цикла (check/tax_pass.rs). Две проверки одной монеты разом возможны:
//! обе настоящие, остаётся последняя. Темп запросов — общая очередь служб вселенной (dex_dex.universe_rps). Счётчик «монет X/Y»
//! сводки хода (check/tax_progress.rs) у циклов общий и показывает проход, начатый последним.
//! Кто вызывает: pools/universe_select_wait.rs; тесты.
//! От чего зависит: check/{tax_pass, tax_asks, tax_cycle_steps, tax_wait, tax_deep, recheck, state}.rs, pools/{listen, progress}.rs.
//! Настройки: tax.retry_s (вся система); через tax_pass.rs — check.probe_parallel [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use alloy_primitives::Address;
use chrono::{DateTime, Utc};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::gateway::urgency::{Urgency, scope};

use super::super::pools::listen::Pools;
use super::recheck::Queue;
use super::tax_asks::Asks;
use super::tax_cycle_steps::secs;
use super::tax_deep::has_deep;
use super::tax_pass::{self, Why};
use super::tax_wait::{self, Waiting};

/// Монета → когда попросили проверить (позднейшая просьба).
type Asked = HashMap<Address, DateTime<Utc>>;

/// Очередь добавок и ждущие повтора.
#[derive(Default)]
struct Want {
    coins: Mutex<Asked>,
    later: Mutex<HashMap<Address, (DateTime<Utc>, Why)>>,
    told: Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Want {
    fn put(&self, coins: impl IntoIterator<Item = (Address, DateTime<Utc>)>) {
        let mut m = lock(&self.coins);
        for (a, at) in coins {
            let t = m.entry(a).or_insert(at);
            *t = (*t).max(at);
        }
        drop(m);
        self.told.notify_one();
    }

    /// Ждущие, дождавшиеся своего пула или ленты, — в очередь (правила основного цикла).
    fn ready(&self, p: &Pools) {
        let waiting: Vec<Waiting> = lock(&self.later).iter().map(|(a, (_, why))| (*a, String::new(), *why)).collect();
        if waiting.is_empty() {
            return;
        }
        let mut now = tax_wait::due_now(&waiting, |a| p.loading.pending(p, a), |a| has_deep(p, &a));
        now.extend(tax_wait::due_lag(&waiting, p.lag.busy()));
        let mut later = lock(&self.later);
        let got: Vec<_> = now.iter().filter_map(|(a, _)| Some((*a, later.remove(a)?.0))).collect();
        drop(later);
        if !got.is_empty() {
            self.put(got);
        }
    }

    /// Вся очередь без монет, проверенных после своей просьбы.
    fn take(&self, p: &Pools) -> Asked {
        let mut got = std::mem::take(&mut *lock(&self.coins));
        got.retain(|a, at| p.checks.coin(a).and_then(|c| c.checked_at).is_none_or(|c| c < *at));
        got
    }
}

/// Второй цикл налогов: задача запускается первой добавкой и живёт, пока жив владелец (задача отбора).
#[derive(Default)]
pub struct Extra {
    want: Arc<Want>,
    job: Option<JoinHandle<()>>,
}

impl Extra {
    /// Монеты — в очередь добавок. Принимает: Pools вселенной, очередь проб пулов через исполнитель, монеты. Расчётной монеты
    /// вселенной нет — очередь ждёт следующей добавки (цикл не запускается). Ошибок нет.
    pub fn add(&mut self, p: &Pools, pass: &Queue, coins: impl IntoIterator<Item = Address>) {
        let (now, usdt) = (Utc::now(), p.tokens.usdt(&p.ctx).ok());
        self.want.put(coins.into_iter().filter(|c| Some(*c) != usdt).map(|c| (c, now)));
        if let (None, Some(usdt)) = (&self.job, usdt) {
            let job = run(p.clone(), usdt, self.want.clone(), pass.clone());
            self.job = Some(tokio::spawn(scope(Urgency::Check, job)));
        }
    }

    /// Основной цикл начат заново со всем отбором: ждущих повторяет он. Новые и идущие монеты остаются здесь. Ошибок нет.
    pub fn handed(&self) {
        lock(&self.want.later).clear();
    }
}

impl Drop for Extra {
    fn drop(&mut self) {
        if let Some(h) = self.job.take() {
            h.abort();
        }
    }
}

/// Цикл добавок (см. шапку). Работает до отмены.
async fn run(p: Pools, usdt: Address, want: Arc<Want>, pass_queue: Queue) {
    let mut seen = HashSet::new();
    let mut again: Option<Instant> = None;
    // Подписка взведена до проверки (как в check/tax_cycle.rs): «пул готов» во время проверки не теряется.
    let ready = p.signals.ready.notified();
    tokio::pin!(ready);
    ready.as_mut().enable();
    loop {
        if again.is_some_and(|t| t <= Instant::now()) {
            let due = std::mem::take(&mut *lock(&want.later));
            want.put(due.into_iter().map(|(a, (at, _))| (a, at)));
            again = None;
        }
        want.ready(&p);
        let asked = want.take(&p);
        if asked.is_empty() {
            let retry = async {
                match again {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = want.told.notified() => {}
                () = &mut ready => {
                    ready.set(p.signals.ready.notified());
                    ready.as_mut().enable();
                }
                () = retry => {}
            }
            continue;
        }
        let list: Vec<(Address, String)> = asked.keys().map(|a| (*a, format!("{a:#x}"))).collect();
        let first = |a: &Address| p.checks.coin(a).is_none_or(|c| c.checked_at.is_none());
        let firsts: HashSet<Address> = asked.keys().copied().filter(first).collect();
        // Заявки «Перепроверить» и откаты продаж берёт основной цикл: здесь их очередь пустая.
        let mut asks = Asks::new(&list, Queue::default(), pass_queue.clone());
        let pass = tax_pass::check(&p, &list, usdt, &mut seen, &firsts, &mut asks).await;
        pass_queue.add(&asked.keys().copied().collect::<Vec<_>>());
        if !pass.again.is_empty() {
            let now = Utc::now();
            want.put(pass.again.iter().map(|a| (*a, now)));
        }
        let waits: Vec<_> =
            pass.waiting.iter().filter(|w| w.2 != Why::Config).filter_map(|w| Some((w.0, (*asked.get(&w.0)?, w.2)))).collect();
        if waits.is_empty() {
            continue;
        }
        if again.is_none() {
            again = secs(&p, "tax.retry_s").await.map(|d| Instant::now() + d);
        }
        lock(&want.later).extend(waits);
    }
}
