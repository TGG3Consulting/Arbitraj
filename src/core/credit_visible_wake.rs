//! Файл: core/credit_visible_wake.rs
//! Что делает: решение 522 — кто ждёт видимости депозита (credit_visible.rs) и как его будит событие баланса.
//! Карта «(биржа, ключ монеты на счёте) → сигнал»: ключ — coin_account::key (решение 416, тот же, что у замка счёта
//! credit_lock.rs), у биржи один остаток монеты на все сети. В карте — слабая ссылка (Weak): ожидание кончилось или
//! отменено — сигнал умирает сам, мёртвые записи чистятся при следующей регистрации. Одна сделка ждёт не больше одного
//! раза одновременно (множество WAITING; выход из ожидания любым путём, в том числе отменой, снимает отметку — Drop у
//! Slot). Событие — только сигнал «перечитай баланс»: значение из события в расчёт доли не идёт.
//! Ключ события не совпал с ключом ждущей, а биржа и тикер те же (событие без сети и контракта, монета биржи в
//! нескольких сетях — venue_ticker::asset_back вернул монету как есть) — строка Warn core.credit_fact один раз на
//! (биржа, тикер) за процесс: ожидание тогда будит только опрос (диагностика, не логика).
//! Событие HTX (живой случай MCRT) — официальная документация HTX Spot API v1, раздел «Subscribe Account Change»,
//! тема accounts.update#${mode}, https://huobiapi.github.io/docs/spot/v1/en/ (прочитано 13.12.2026): режим 2 —
//! «Whenever account balance or available balance changed, it will be updated together.»; поле accountType —
//! «account type, valid value: trade, loan, interest»; поле changeType — «Change type, valid value:
//! order-place,order-match,order-refund,order-cancel,order-fee-refund,margin-transfer,margin-loan,» и далее
//! margin-interest, margin-repay, deposit, withdraw, other. Поступление депозита — changeType = deposit, accountType =
//! trade (разбор — venues/htx/account_update.rs, в ядро — BalanceKind::Deposit). Будит любое изменение монеты: решение
//! принимает перечитанный REST-факт.
//!
//! Кто вызывает: core/credit_visible.rs (register), core/credit_visible_watch.rs (listen), core/credit_event.rs (wake).
//! От чего зависит: coin_account.rs, coin_key.rs, engine.rs (lk), deps.rs (журнал), tokio::sync::Notify.
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use tokio::sync::Notify;

use crate::core::types::{Asset, BalanceChange, BalanceKind, VenueId};
use crate::storage::journal::Level;

use super::coin_key::CoinKey;
use super::engine::{Core, lk};

/// (биржа, ключ монеты на счёте) → (сигнал, тикер ждущей — для диагностики промаха ключа).
type Map = HashMap<(VenueId, CoinKey), (Weak<Notify>, String)>;

static WAKE: LazyLock<Mutex<Map>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// ID сделок, которые сейчас ждут видимости депозита.
static WAITING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// (биржа, тикер), о промахе ключа которых уже написано в журнал.
static WARNED: LazyLock<Mutex<HashSet<(VenueId, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Место ждущей: сигнал и отметка «сделка ждёт» (снимается при выходе из ожидания, в том числе при отмене).
pub struct Slot {
    pub n: Arc<Notify>,
    id: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        lk(&WAITING).remove(&self.id);
    }
}

/// Что делает: регистрирует ожидание сделки `id` по монете `a` на бирже `v`. Принимает: биржу, монету, ID сделки.
/// Возвращает: Slot; None — эта сделка уже ждёт (второе ожидание той же сделки — признак ошибки, не ждём). Ошибок нет.
pub fn register(v: &VenueId, a: &Asset, id: &str) -> Option<Slot> {
    if !lk(&WAITING).insert(id.to_string()) {
        return None;
    }
    let n = listen(v, a);
    Some(Slot {
        n,
        id: id.to_string(),
    })
}

/// Что делает: сигнал пробуждения по монете `a` на бирже `v` (без отметки «сделка ждёт» — для сторожа после предела,
/// credit_visible_watch.rs). Принимает: биржу, монету. Возвращает: сигнал (общий для всех ждущих этой монеты). Ошибок нет.
pub fn listen(v: &VenueId, a: &Asset) -> Arc<Notify> {
    let key = (v.clone(), super::coin_account::key(v, a));
    let mut m = lk(&WAKE);
    m.retain(|_, (w, _)| w.strong_count() > 0);
    match m.get(&key).and_then(|(w, _)| w.upgrade()) {
        Some(n) => n,
        None => {
            let n = Arc::new(Notify::new());
            m.insert(key, (Arc::downgrade(&n), a.ticker.clone()));
            n
        }
    }
}

/// Что делает: будит ждущих видимости депозита монеты события (синхронно, без замков ядра; нет ждущих — ничего).
/// Принимает: ядро, событие изменения баланса (монета — уже монета ядра, venue_ticker::asset_back). Ошибок нет.
pub fn wake(core: &Core, b: &BalanceChange) {
    let m = lk(&WAKE);
    if m.is_empty() {
        return;
    }
    let key = (
        b.venue.clone(),
        super::coin_account::key(&b.venue, &b.asset),
    );
    if let Some(n) = m.get(&key).and_then(|(w, _)| w.upgrade()) {
        n.notify_waiters();
        return;
    }
    let miss = b.kind == BalanceKind::Deposit
        && m.iter().any(|((v, _), (w, t))| {
            *v == b.venue && w.strong_count() > 0 && t.eq_ignore_ascii_case(&b.asset.ticker)
        });
    drop(m);
    if !miss || !lk(&WARNED).insert((b.venue.clone(), b.asset.ticker.to_uppercase())) {
        return;
    }
    let text = format!(
        "{} {}: событие поступления не совпало по ключу монеты с ожидающей видимости депозита сделкой (решение 522) — \
         её разбудит только опрос venue.status_poll_ms или предел transfer.credit_visible_wait_ms",
        b.venue.0, b.asset.ticker
    );
    let (c, v) = (core.clone(), b.venue.0.clone());
    tokio::spawn(async move {
        c.inner
            .deps
            .log(Level::Warn, "core.credit_fact", Some(&v), text, None)
            .await;
    });
}
