//! Файл: core/return_prep.rs
//! Что делает: решение 681 — попытки вывода одного перевода и признак «возврат готовится, вывод ещё не запрошен»: один объект
//! Tries. Две сделки одной монеты возвращались на одну биржу и ждали друг друга до предела: у обеих шаг «перевод», обе
//! выглядели депозитом в пути, хотя вывода не запрашивала ни одна.
//! - Признак (waiting) стоит только у возврата, который сначала ждёт чистого счёта получателя (transfers.rs previous):
//!   монет этого возврата на счёте получателя нет. Больше он ничего не обещает: чужие монеты своими не делает.
//! - ask снимает признак и отмечает запрос одним действием, прямо перед withdraw: между ними нет await
//!   (сторож tests/return_wait_guard_681.rs). Обратно признак ставит только next — если все прежние попытки доказанно
//!   не ушли (OpError::withdraw_unsent). Неизвестный исход признак не возвращает.
//! - После попытки с неизвестным исходом следующая сорвалась до запроса — итог «исход неизвестен» (unknown), а не «не
//!   ушло»: раньше сделка продавала монеты, которые могли уже уехать.
//! - Перевод «не попал в блок» без нашей отмены (not_included_free) — третье состояние: срыв следующей попытки остаётся
//!   прежней ошибкой, но «не отправляли» о таком переводе не говорим.
//!
//! Только память: перезапуск, отмена и паника признак снимают (Drop) — сделка снова видна соседям «в пути». В базу не пишется.
//! Замки: карта — лист: читатель (remain_others.rs) держит замок сделок, владелец признака его не берёт.
//! Кто вызывает: transfers.rs (send_trade, send_route, send_as, go), remain_others.rs и credit_base.rs (waiting).
//! От чего зависит: op_error.rs, gateway/errors.rs. Настройки: нет.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::core::types::VenueId;
use crate::gateway::errors::{ErrorCode, GatewayError};

use super::op_error::OpError;

/// ID сделки → (получатель возврата, поколение записи).
type Map = HashMap<String, (VenueId, u64)>;

static WAITING: LazyLock<Mutex<Map>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static GEN: AtomicU64 = AtomicU64::new(1);

/// Карта признаков; отравленный замок — как есть. Ошибок нет.
fn map() -> MutexGuard<'static, Map> {
    WAITING.lock().unwrap_or_else(|p| p.into_inner())
}

/// Что делает: готовит ли сделка возврат на эту площадку, ещё не запросив вывода. Принимает: ID сделки, площадку.
/// Возвращает: да/нет. Ошибок нет.
pub fn waiting(deal: &str, to: &VenueId) -> bool {
    map().get(deal).is_some_and(|(v, _)| v == to)
}

/// Признак одного возврата. Drop снимает только запись своего поколения: новый возврат той же сделки не задевает.
struct Prep {
    deal: String,
    to: VenueId,
    epoch: u64,
}

impl Prep {
    /// Ставит признак. Ошибок нет.
    fn raise(&self) {
        map().insert(self.deal.clone(), (self.to.clone(), self.epoch));
    }

    /// Снимает признак своего поколения. Ошибок нет.
    fn lower(&self) {
        let mut m = map();
        if m.get(&self.deal).is_some_and(|(_, e)| *e == self.epoch) {
            m.remove(&self.deal);
        }
    }
}

impl Drop for Prep {
    fn drop(&mut self) {
        self.lower();
    }
}

/// Попытки вывода одного перевода (шапка). У обычного перевода признака нет — только поля на стеке.
#[derive(Default)]
pub struct Tries {
    prep: Option<Prep>,
    /// В этом круге вывод уже запрошен.
    asked: bool,
    /// Первая попытка, чей исход неизвестен (вторая заменяет её, только если по ней вывод можно найти, а по первой — нет).
    doubt: Option<Box<GatewayError>>,
    /// Была попытка «не попал в блок» без нашей отмены.
    loose: bool,
}

impl Tries {
    /// Что делает: перевод — возврат, который ждёт чистого счёта получателя: ставит признак. Принимает: ID сделки,
    /// получателя. Ошибок нет.
    pub fn prepare(&mut self, deal: &str, to: &VenueId) {
        let epoch = GEN.fetch_add(1, Ordering::Relaxed);
        let p = Prep { deal: deal.to_string(), to: to.clone(), epoch };
        p.raise();
        self.prep = Some(p);
    }

    /// Все прежние попытки доказанно не ушли (или их не было). Ошибок нет.
    fn clean(&self) -> bool {
        self.doubt.is_none() && !self.loose
    }

    /// Что делает: начало круга отправки. Прежние попытки доказанно не ушли — признак снова стоит. Ошибок нет.
    pub fn next(&mut self) {
        if self.clean() {
            self.asked = false;
            if let Some(p) = &self.prep {
                p.raise();
            }
        }
    }

    /// Что делает: вывод запрашивается сейчас — признак снят, запрос отмечен. Следующим действием — withdraw. Ошибок нет.
    pub fn ask(&mut self) {
        if let Some(p) = &self.prep {
            p.lower();
        }
        self.asked = true;
    }

    /// Что делает: запоминает ошибку вывода: не ушёл / не попал в блок / исход неизвестен. Принимает: ошибку. Ошибок нет.
    pub fn failed(&mut self, e: &GatewayError) {
        let op = OpError::from(e);
        if op.withdraw_unsent() {
            return;
        }
        if op.not_included_free() {
            self.loose = true;
            return;
        }
        let found = |x: &GatewayError| x.tx.is_some() || x.pending.is_some();
        if self.doubt.as_deref().is_none_or(|old| found(e) && !found(old)) {
            self.doubt = Some(Box::new(e.clone()));
        }
    }

    /// Что делает: вывод этого перевода доказанно не запрашивался или прежние запросы доказанно не ушли, а последний круг
    /// до запроса не дошёл. Отказ площадки — нет: он сам и есть ответ на запрос. Ошибок нет.
    pub fn not_sent(&self) -> bool {
        !self.asked && self.clean()
    }

    /// Что делает: следующая попытка сорвалась до запроса, а исход прежней неизвестен. Принимает: причину срыва.
    /// Возвращает: ошибку «исход неизвестен» с тем, по чему прежнюю попытку искать; None — неизвестных попыток не было.
    pub fn unknown(&self, why: &str) -> Option<GatewayError> {
        let mut e = GatewayError::clone(self.doubt.as_deref()?);
        e.message = format!(
            "исход прежней попытки вывода неизвестен ({}); следующая не отправлена: {why} — вывод не повторяем",
            e.message
        );
        e.code = ErrorCode::OutcomeUnknown;
        e.unsent = false;
        Some(e)
    }
}

#[cfg(test)]
#[path = "return_prep_tests.rs"]
mod tests;
