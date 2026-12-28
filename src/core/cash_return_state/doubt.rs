//! Файл: core/cash_return_state/doubt.rs
//! Что делает: решение 611 — признак «перевод мог уйти» у части возврата USDT: явное поле записи, а не слова причины.
//! - Ставится по ошибке перевода (OpError::withdraw_unsent = нет), при перезапуске посреди перевода и обрыве задачи.
//! - Новая неудача его не снимает: Deal.usdt_doubt держит площадку части, пока часть не «вернулись» и не «перегнано вручную».
//! - Площадка вывод приняла (Deal.usdt_accepted) — это в причине; new_attempt снимает запись с резерва, след остаётся здесь.
//! - Старые записи без поля — по словам причины, как до решения 611.
//!
//! Кто вызывает: cash_return_state.rs, cash_return_deal.rs, cash_return_pieces.rs (settle), cash_return_parts.rs (track),
//! cash_accepted.rs (remember), manual_cash.rs, manual_cash_credit.rs, fund_book_cmd.rs, cash_return/failed.rs, gas_buy.rs.
//! От чего зависит: deal.rs, cash_return_parts.rs, cash_accepted.rs, op_error.rs.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_return_parts::get;
use crate::core::deal::Deal;
use crate::core::op_error::OpError;
use crate::core::types::VenueId;

use super::UsdtReturn;

/// Просьба к человеку, когда перевод мог уйти.
pub const CHECK: &str = "проверьте на обеих площадках, ушёл ли перевод";

/// Прошлый перевод части мог уйти (Deal.usdt_doubt).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Doubt {
    pub at: VenueId,
    /// Когда часть последний раз стала «не вернулись» (мс): второе подтверждение относится только к этой записи.
    pub since_ms: i64,
    /// ID перевода, который площадка приняла.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<String>,
    /// Решение 770: валюта части; None — основная валюта площадки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cur: Option<String>,
    /// Решение 770: номер части на площадке; None — первая.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
}

/// Причина «не вернулись» и мог ли перевод уйти.
#[derive(Debug, Clone, Copy)]
pub struct Why<'a> {
    pub text: &'a str,
    pub maybe: bool,
}

impl<'a> Why<'a> {
    /// Перевод точно не уходил.
    pub fn unsent(text: &'a str) -> Self {
        Self { text, maybe: false }
    }

    /// Перевод мог уйти.
    pub fn maybe(text: &'a str) -> Self {
        Self { text, maybe: true }
    }

    /// По ошибке перевода.
    pub fn of(text: &'a str, e: &OpError) -> Self {
        Self { text, maybe: maybe(e) }
    }

    /// Состояние части с этой причиной. Принимает: сумму, где лежат.
    pub fn state(self, amount: Decimal, at: &VenueId) -> UsdtReturn {
        UsdtReturn::NotReturned {
            result_at_failure: None,
            amount,
            at: at.clone(),
            why: self.text.to_string(),
            maybe_sent: Some(self.maybe),
            cur: None,
            no: None,
        }
    }
}

/// Мог ли уйти перевод с этой ошибкой. Ошибок нет.
pub fn maybe(e: &OpError) -> bool {
    e.outcome_unknown() || !e.withdraw_unsent()
}

/// Мог ли уйти перевод части «не вернулись»: поле записи; у старой записи без поля — слова причины. Ошибок нет.
pub fn maybe_sent(p: &UsdtReturn) -> bool {
    match p {
        UsdtReturn::NotReturned { maybe_sent, why, .. } => {
            maybe_sent.unwrap_or_else(|| why.contains("ушёл ли перевод") || why.contains("мог уйти"))
        }
        _ => false,
    }
}

/// Метка записи для второго подтверждения (0 — запись без отметки времени). Принимает: сделку, площадку части.
pub fn token(d: &Deal, at: &VenueId) -> i64 {
    d.usdt_doubt.iter().find(|x| x.at == *at).map_or(0, |x| x.since_ms)
}

/// ID вывода части, принятого площадкой (текущая попытка). Ошибок нет.
fn accepted(d: &Deal, at: &VenueId) -> Option<String> {
    let amount = match get(d, Some(at))? {
        UsdtReturn::Pending { amount, .. } | UsdtReturn::Retrying { amount, .. } | UsdtReturn::NotReturned { amount, .. } => *amount,
        UsdtReturn::Done { .. } | UsdtReturn::Manual { .. } => return None,
    };
    crate::core::cash_accepted::sent_of(d, at, amount).1.pop()
}

/// Полная причина и признак: к причине попытки — что известно о прошлых. Принимает: сделку, площадку, причину. Ошибок нет.
pub fn settle(d: &Deal, at: &VenueId, why: Why) -> (String, bool) {
    let old = d.usdt_doubt.iter().find(|x| x.at == *at);
    let before = old.is_some() || get(d, Some(at)).is_some_and(maybe_sent);
    let relay = accepted(d, at).or_else(|| old.and_then(|x| x.accepted.clone()));
    let mut text = why.text.to_string();
    if let Some(r) = &relay {
        text.push_str(&format!("; площадка вывод приняла (перевод {r})"));
    }
    let maybe = why.maybe || before || relay.is_some();
    if maybe && !why.maybe {
        text.push_str(&format!("; прошлый перевод мог уйти — {CHECK}"));
    }
    (text, maybe)
}

/// Новая попытка снимает «вывод принят» с резерва — след остаётся. Зовётся под замком учёта, до put «идёт». Ошибок нет.
pub fn remember(d: &mut Deal, at: &VenueId) {
    let Some(relay) = accepted(d, at) else {
        return;
    };
    entry(d, at).accepted = Some(relay);
}

/// Смена состояния части (cash_return_parts::put): закончена — признак снят; «не вернулись» — прошлый признак остаётся, метка
/// новая; «идёт» после «мог уйти» — признак ждёт исхода. Принимает: сделку до смены, новое состояние. Ошибок нет.
pub fn track(d: &mut Deal, state: &mut UsdtReturn) {
    let at = state.venue().clone();
    if state.finished() {
        return d.usdt_doubt.retain(|x| x.at != at);
    }
    let before = d.usdt_doubt.iter().any(|x| x.at == at) || get(d, Some(&at)).is_some_and(maybe_sent);
    if let UsdtReturn::NotReturned { maybe_sent, .. } = state {
        if before {
            *maybe_sent = Some(true);
        }
        if *maybe_sent == Some(true) {
            let x = entry(d, &at);
            x.since_ms = chrono::Utc::now().timestamp_millis().max(x.since_ms + 1);
        }
    } else if before {
        entry(d, &at);
    }
}

/// Отметка площадки; нет — новая.
fn entry<'a>(d: &'a mut Deal, at: &VenueId) -> &'a mut Doubt {
    let i = d.usdt_doubt.iter().position(|x| x.at == *at).unwrap_or_else(|| {
        d.usdt_doubt.push(Doubt { at: at.clone(), since_ms: 0, accepted: None, cur: None, no: None });
        d.usdt_doubt.len() - 1
    });
    &mut d.usdt_doubt[i]
}
