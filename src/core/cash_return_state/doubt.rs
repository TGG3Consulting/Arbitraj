//! Файл: core/cash_return_state/doubt.rs
//! Что делает: решение 611 — признак «перевод мог уйти» у части возврата USDT: явное поле записи, а не слова причины.
//! - Ставится по ошибке перевода (OpError::withdraw_unsent = нет), при перезапуске посреди перевода и обрыве задачи.
//! - Новая неудача его не снимает: Deal.usdt_doubt держит место части (площадка и номер), пока часть не «вернулись» и не «перегнано вручную».
//! - Площадка вывод приняла (Deal.usdt_accepted) — это в причине; new_attempt снимает запись с резерва, след остаётся здесь.
//! - Старые записи без поля — по словам причины, как до решения 611.
//!
//! Кто вызывает: cash_return_state.rs, cash_return_deal.rs, cash_return_pieces.rs (settle), cash_return_parts.rs (track),
//! cash_accepted.rs (remember), manual_cash.rs, manual_cash_credit.rs, fund_book_cmd.rs, cash_return/failed.rs, gas_buy.rs.
//! От чего зависит: deal.rs, cash_return_parts.rs, cash_accepted.rs, op_error.rs.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_return_parts::{Spot, part};
use crate::core::deal::Deal;
use crate::core::op_error::OpError;
use crate::core::types::VenueId;

use super::{Swap, UsdtReturn};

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

impl Doubt {
    /// Место части, о которой отметка. Ошибок нет.
    fn spot(&self) -> Spot {
        Spot { at: self.at.clone(), no: self.no }
    }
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

    /// Состояние части с этой причиной. Принимает: сумму, место части.
    pub fn state(self, amount: Decimal, spot: impl Into<Spot>) -> UsdtReturn {
        let Spot { at, no } = spot.into();
        UsdtReturn::NotReturned {
            result_at_failure: None,
            amount,
            at,
            why: self.text.to_string(),
            maybe_sent: Some(self.maybe),
            cur: None,
            no,
        }
    }
}

/// Мог ли уйти перевод с этой ошибкой. Ошибок нет.
pub fn maybe(e: &OpError) -> bool {
    e.outcome_unknown() || !e.withdraw_unsent()
}

/// Могли ли деньги части уйти, а бот не знает: перевод части «не вернулись» или ордер обмена, о котором решает человек. Ошибок нет.
pub fn maybe_sent(p: &UsdtReturn) -> bool {
    match p {
        UsdtReturn::Converting { step: Swap::Human { maybe_sent, .. }, .. } => *maybe_sent,
        UsdtReturn::Converting { step: Swap::Sent { ask, .. }, .. } => ask.is_some(),
        UsdtReturn::Converting { step: Swap::Ready { .. } | Swap::Refused { .. }, .. }
        | UsdtReturn::NotReturned { .. }
        | UsdtReturn::Pending { .. }
        | UsdtReturn::Retrying { .. }
        | UsdtReturn::Done { .. }
        | UsdtReturn::Manual { .. } => relay_maybe_sent(p),
    }
}

/// Мог ли уйти перевод части «не вернулись»: поле записи; у старой записи без поля — слова причины. Отметку «мог уйти» (Doubt) ставит только он:
/// неясный ордер обмена перевода не касается. Ошибок нет.
fn relay_maybe_sent(p: &UsdtReturn) -> bool {
    match p {
        UsdtReturn::NotReturned { maybe_sent, why, .. } => {
            maybe_sent.unwrap_or_else(|| why.contains("ушёл ли перевод") || why.contains("мог уйти"))
        }
        UsdtReturn::Pending { .. }
        | UsdtReturn::Retrying { .. }
        | UsdtReturn::Converting { .. }
        | UsdtReturn::Done { .. }
        | UsdtReturn::Manual { .. } => false,
    }
}

/// Метка записи для второго подтверждения (0 — запись без отметки времени). Принимает: сделку, место части.
pub fn token(d: &Deal, spot: impl Into<Spot>) -> i64 {
    found(d, &spot.into()).map_or(0, |x| x.since_ms)
}

/// Отметка части. Ошибок нет.
fn found<'a>(d: &'a Deal, spot: &Spot) -> Option<&'a Doubt> {
    d.usdt_doubt.iter().find(|x| x.spot() == *spot)
}

/// ID вывода части, принятого площадкой (текущая попытка). Ошибок нет.
fn accepted(d: &Deal, spot: &Spot) -> Option<String> {
    let p = part(d, spot).filter(|p| !p.finished())?;
    crate::core::cash_accepted::sent_of(d, p).1.pop()
}

/// Полная причина и признак: к причине попытки — что известно о прошлых. Принимает: сделку, место части, причину. Ошибок нет.
pub fn settle(d: &Deal, spot: impl Into<Spot>, why: Why) -> (String, bool) {
    let spot = spot.into();
    let old = found(d, &spot);
    let before = old.is_some() || part(d, &spot).is_some_and(relay_maybe_sent);
    let relay = accepted(d, &spot).or_else(|| old.and_then(|x| x.accepted.clone()));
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
pub fn remember(d: &mut Deal, spot: &Spot) {
    let Some(relay) = accepted(d, spot) else {
        return;
    };
    let cur = part(d, spot).and_then(UsdtReturn::cur).map(str::to_string);
    entry(d, spot, cur).accepted = Some(relay);
}

/// Смена состояния части (cash_return_parts::put): закончена — признак снят; «не вернулись» — прошлый признак остаётся, метка
/// новая; «идёт» после «мог уйти» — признак ждёт исхода. Принимает: сделку до смены, новое состояние. Ошибок нет.
pub fn track(d: &mut Deal, state: &mut UsdtReturn) {
    let (spot, cur) = (state.spot(), state.cur().map(str::to_string));
    if state.finished() {
        return d.usdt_doubt.retain(|x| x.spot() != spot);
    }
    let before = found(d, &spot).is_some() || part(d, &spot).is_some_and(relay_maybe_sent);
    if let UsdtReturn::NotReturned { maybe_sent, .. } = state {
        if before {
            *maybe_sent = Some(true);
        }
        if *maybe_sent == Some(true) {
            let x = entry(d, &spot, cur);
            x.since_ms = chrono::Utc::now().timestamp_millis().max(x.since_ms + 1);
        }
    } else if before {
        entry(d, &spot, cur);
    }
}

/// Отметка части; нет — новая, с валютой части.
fn entry<'a>(d: &'a mut Deal, spot: &Spot, cur: Option<String>) -> &'a mut Doubt {
    let i = d.usdt_doubt.iter().position(|x| x.spot() == *spot).unwrap_or_else(|| {
        d.usdt_doubt.push(Doubt { at: spot.at.clone(), since_ms: 0, accepted: None, cur, no: spot.no });
        d.usdt_doubt.len() - 1
    });
    &mut d.usdt_doubt[i]
}
