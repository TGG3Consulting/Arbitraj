//! Файл: core/cash_return_state/converting.rs
//! Что делает: решение 770 — шаг обмена валют в возврате выручки (UsdtReturn::Converting): что с ордером обмена сейчас и чего он ждёт. Плюс
//! функции состояния части — единственный способ прочитать её вне core/cash_return_state* (сторож tests/return_state_guard_770.rs): новое
//! состояние добавляется здесь, а не в каждом читателе, и ни один его молча не пропустит.
//! Кто вызывает: резерв (cash_return_hold.rs), сеть и подписка (net_hold.rs, feed_hold.rs), закрытие сделки (deal_return_cost.rs), экран,
//! Telegram, отчёты. Сам обмен — core/cash_swap (через change.rs).
//! От чего зависит: cash_return_state.rs (UsdtReturn). Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_return_parts::Spot;
use crate::core::types::{TradeRequest, VenueId};
use crate::gateway::pending::PendingRef;

use super::{Account, UsdtReturn};

/// Событие, после которого точно отказанный обмен повторяется: таймера и предела попыток нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitFor {
    /// Денег стало больше: пришли или их отпустила другая сделка.
    Money,
    /// Новый кадр стакана пары с другой лучшей ценой.
    Frame,
    /// Обновились правила пары (минимум, шаг) или сумма обмена.
    Rules,
    /// Пара снова торгуется.
    Pair,
    /// Кончилась пауза биржи после превышения лимита запросов.
    Limit,
    /// Сменились секреты.
    Secrets,
    /// Обмен кошельком DEX: транзакция стоила газа и ничего не дала — одна попытка ещё, после паузы опроса площадки.
    Gas,
    /// То же второй раз подряд: сам бот больше не пробует, продолжит человек.
    Person,
}

/// Шаг обмена.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Swap {
    /// Ордера нет. why — чего ждём (на экран); None — очередь за следующим ордером.
    Ready {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// ID ордера записан, ордер отправлен или вот-вот уйдёт: исход ищется по записи.
    Sent {
        req: Box<TradeRequest>,
        pending: Box<PendingRef>,
        /// Номер ордера биржи; None — ответа ещё не было.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order_id: Option<String>,
        /// Сколько получаемой валюты ждём от этого ордера: она в резерве вместе с уже полученной.
        expect: Decimal,
        at: DateTime<Utc>,
        /// Срок подписи запроса у биржи, мс; None — биржа его не назвала.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_ms: Option<u64>,
        /// На каком счёте ставился ордер; None — биржа счёт не называет или запись старая: после перезапуска исход доказать нечем.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<Account>,
        /// Почему нужен человек: бот ордер не нашёл. Поиск при этом идёт дальше. None — бот справляется сам.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<String>,
    },
    /// Биржа точно отказала: ордера нет, повтор — после события.
    Refused { why: String, wait: WaitFor },
    /// Решает человек. maybe_sent — ордер мог исполниться.
    Human { why: String, maybe_sent: bool },
}

impl PartialEq for Swap {
    /// Запрос и «чем найти» равенства не имеют (TradeRequest, PendingRef): ордер узнаётся по своему ID и времени записи.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ready { why: a }, Self::Ready { why: b }) => a == b,
            (
                Self::Sent { req: r, pending: p, order_id, expect, at, window_ms, account, ask },
                Self::Sent { req: r2, pending: p2, order_id: o2, expect: e2, at: at2, window_ms: w2, account: a2, ask: k2 },
            ) => (&r.client_id, p, order_id, expect, at, window_ms, account, ask) == (&r2.client_id, p2, o2, e2, at2, w2, a2, k2),
            (Self::Refused { why: a, wait: w }, Self::Refused { why: b, wait: v }) => (a, w) == (b, v),
            (Self::Human { why: a, maybe_sent: m }, Self::Human { why: b, maybe_sent: n }) => (a, m) == (b, n),
            (Self::Ready { .. } | Self::Sent { .. } | Self::Refused { .. } | Self::Human { .. }, _) => false,
        }
    }
}

/// Деньги части, закреплённые за сделкой: где, в какой валюте (None — основная валюта площадки), сколько.
#[derive(Debug, Clone, PartialEq)]
pub struct Money<'a> {
    pub at: &'a VenueId,
    pub cur: Option<&'a str>,
    pub amount: Decimal,
    /// Сколько из суммы ещё не пришло: ждём от отправленного ордера обмена. На счёте этих денег нет.
    pub coming: Decimal,
}

/// Кнопка части.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// «Перегнать» и «Перегнано вручную».
    Return,
    /// Повтор перевода, который делает сам бот.
    Retry,
}

/// Чего часть ждёт от человека.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Human<'a> {
    /// Где лежат деньги и в какой валюте (None — в записи не названа).
    pub at: &'a VenueId,
    pub cur: Option<&'a str>,
    pub amount: Decimal,
    pub why: &'a str,
    /// Итог сделки на момент отказа части; None — неизвестен.
    pub result: Option<Decimal>,
}

/// Состояние части для текста: одно место на слово, суммы и площадки. Слова вокруг — у экрана.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Label<'a> {
    /// Перевод идёт.
    Going { amount: Decimal, from: &'a VenueId, to: &'a VenueId },
    /// Перевод ждёт повтора.
    Waits { amount: Decimal, from: &'a VenueId, to: &'a VenueId, tries: u64, why: &'a str },
    /// Обмен валют: осталось отдать, сколько уже получено, где идёт.
    Swaps { left: Decimal, give: &'a str, got: Decimal, take: &'a str, at: &'a VenueId, to: &'a VenueId, step: &'a Swap },
    Back { amount: Decimal, credited: Decimal, from: &'a VenueId, to: &'a VenueId },
    /// Не вернулись.
    Lost { amount: Decimal, at: &'a VenueId, why: &'a str },
    /// Перегнано вручную.
    ByHand { amount: Decimal, credited: Option<Decimal>, at: &'a VenueId, to: &'a VenueId },
}

impl Swap {
    /// Что с обменом — словами для человека. Ошибок нет.
    pub fn words(&self) -> String {
        match self {
            Self::Ready { why: None } => "готовится".into(),
            Self::Ready { why: Some(w) } => format!("ждёт: {w}"),
            Self::Sent { ask: None, .. } => "ордер отправлен".into(),
            Self::Sent { ask: Some(why), .. } => format!("исход ордера неизвестен: {why} — бот ищет его, нужно ваше решение"),
            Self::Refused { why, wait: WaitFor::Person } => format!("нужно ваше решение: обмен дважды не прошёл, газ потрачен — {why}"),
            Self::Refused { why, wait: WaitFor::Gas } => format!("обмен не прошёл, газ потрачен: {why} — попробуем ещё раз"),
            Self::Refused { why, .. } => format!("отказ биржи: {why} — повторим сами"),
            Self::Human { why, .. } => format!("нужно ваше решение: {why}"),
        }
    }
}

/// Новое состояние части — для тех, кто вне core/cash_return_state*. Валюта не названа — её переносит cash_return_parts::put.
impl UsdtReturn {
    /// Перевод начат. Принимает: сумму, место части, куда, валюту. Ошибок нет.
    pub fn start(amount: Decimal, spot: impl Into<Spot>, to: VenueId, cur: Option<String>) -> Self {
        let Spot { at: from, no } = spot.into();
        Self::Pending { amount, from, to, cur, no, unasked: false }
    }

    /// Перевод не состоялся и точно не ушёл — ждёт повтора. Принимает: сумму, место, куда, сколько повторов сделано, причину. Ошибок нет.
    pub fn wait_retry(amount: Decimal, spot: impl Into<Spot>, to: VenueId, tries: u64, why: String) -> Self {
        let Spot { at: from, no } = spot.into();
        Self::Retrying { amount, from, to, tries, why, cur: None, no }
    }

    /// «Перегнано вручную». Принимает: сумму, место, куда, кто нажал, сколько зачислено (None — не назвал). Ошибок нет.
    pub fn by_hand(amount: Decimal, spot: impl Into<Spot>, to: VenueId, by: String, credited: Option<Decimal>) -> Self {
        let Spot { at, no } = spot.into();
        Self::Manual { amount, at, to, by, credited, cur: None, no }
    }

    /// Новая причина ожидания у части «ждёт повтора». Возвращает: false — та же причина уже стоит или часть повтора не ждёт. Ошибок нет.
    pub fn new_reason(&mut self, text: &str) -> bool {
        match self {
            Self::Retrying { why, .. } if why != text => {
                text.clone_into(why);
                true
            }
            Self::Retrying { .. }
            | Self::Pending { .. }
            | Self::Converting { .. }
            | Self::Done { .. }
            | Self::NotReturned { .. }
            | Self::Manual { .. } => false,
        }
    }

    /// Пометка «вывода ещё не просили» (впереди был обмен): ставит или снимает. Возвращает: true — изменилась; у части, чей перевод не начат, пометки нет. Ошибок нет.
    pub fn mark_unasked(&mut self, on: bool) -> bool {
        match self {
            Self::Pending { unasked, .. } => std::mem::replace(unasked, on) != on,
            Self::Retrying { .. } | Self::Converting { .. } | Self::Done { .. } | Self::NotReturned { .. } | Self::Manual { .. } => false,
        }
    }

    /// Подпись валюты части. Ошибок нет.
    pub fn sign(&mut self, name: String) {
        match self {
            Self::Pending { cur, .. }
            | Self::Done { cur, .. }
            | Self::Retrying { cur, .. }
            | Self::Converting { cur, .. }
            | Self::NotReturned { cur, .. }
            | Self::Manual { cur, .. } => *cur = Some(name),
        }
    }
}

impl UsdtReturn {
    /// Площадка-отправитель части: по ней (и номеру) часть узнаётся. У обмена после прихода деньги уже на получателе — см. holding. Ошибок нет.
    pub fn venue(&self) -> &VenueId {
        match self {
            Self::Pending { from, .. } | Self::Done { from, .. } | Self::Retrying { from, .. } | Self::Converting { from, .. } => from,
            Self::NotReturned { at, .. } | Self::Manual { at, .. } => at,
        }
    }

    /// Место части: площадка-отправитель и номер. Ошибок нет.
    pub fn spot(&self) -> Spot {
        let no = match self {
            Self::Pending { no, .. }
            | Self::Done { no, .. }
            | Self::Retrying { no, .. }
            | Self::Converting { no, .. }
            | Self::NotReturned { no, .. }
            | Self::Manual { no, .. } => *no,
        };
        Spot { at: self.venue().clone(), no }
    }

    /// Подпись валюты части (решение 770): тикер; None — в записи не названа. У обмена — валюта, которая уходит дальше. Ошибок нет.
    pub fn cur(&self) -> Option<&str> {
        match self {
            Self::Pending { cur, .. }
            | Self::Done { cur, .. }
            | Self::Retrying { cur, .. }
            | Self::Converting { cur, .. }
            | Self::NotReturned { cur, .. }
            | Self::Manual { cur, .. } => cur.as_deref(),
        }
    }

    /// Сумма части в её валюте; у обмена — сколько меняем, в отдаваемой. Ошибок нет.
    pub fn amount(&self) -> Decimal {
        match self {
            Self::Pending { amount, .. }
            | Self::Done { amount, .. }
            | Self::Retrying { amount, .. }
            | Self::Converting { amount, .. }
            | Self::NotReturned { amount, .. }
            | Self::Manual { amount, .. } => *amount,
        }
    }

    /// Часть закончена: вернулись или перегнано вручную. Ошибок нет.
    pub fn finished(&self) -> bool {
        match self {
            Self::Done { .. } | Self::Manual { .. } => true,
            Self::Pending { .. } | Self::Retrying { .. } | Self::Converting { .. } | Self::NotReturned { .. } => false,
        }
    }

    /// Деньги ещё в работе: перевод идёт или ждёт повтора, обмен не закончен. Ошибок нет.
    pub fn in_progress(&self) -> bool {
        match self {
            Self::Pending { .. } | Self::Retrying { .. } | Self::Converting { .. } => true,
            Self::Done { .. } | Self::NotReturned { .. } | Self::Manual { .. } => false,
        }
    }

    /// Откуда и куда часть, которая ещё в работе; у остальных — None. Ошибок нет.
    pub fn way(&self) -> Option<(&VenueId, &VenueId)> {
        match self {
            Self::Pending { from, to, .. } | Self::Retrying { from, to, .. } | Self::Converting { from, to, .. } => Some((from, to)),
            Self::Done { .. } | Self::NotReturned { .. } | Self::Manual { .. } => None,
        }
    }

    /// Перевод сейчас идёт или мог уйти: откуда, куда. Ожидание повтора и обмен — None: перевода нет. Ошибок нет.
    pub fn moving(&self) -> Option<(&VenueId, &VenueId)> {
        match self {
            Self::Pending { from, to, .. } => Some((from, to)),
            Self::Retrying { .. } | Self::Converting { .. } | Self::Done { .. } | Self::NotReturned { .. } | Self::Manual { .. } => None,
        }
    }

    /// Что закреплено за сделкой (до вычета принятых выводов). У обмена — обе валюты: неотданное и полученное вместе с ожидаемым от
    /// отправленного ордера; между двумя ордерами полученное никто не потратит. Ошибок нет.
    pub fn holding(&self) -> Vec<Money<'_>> {
        match self {
            Self::Pending { amount, from: at, cur, .. } | Self::Retrying { amount, from: at, cur, .. } | Self::NotReturned { amount, at, cur, .. } => {
                vec![Money { at, cur: cur.as_deref(), amount: *amount, coming: Decimal::ZERO }]
            }
            Self::Converting { amount, give, take, at, given, got, step, .. } => {
                let expect = match step {
                    Swap::Sent { expect, .. } => *expect,
                    Swap::Ready { .. } | Swap::Refused { .. } | Swap::Human { .. } => Decimal::ZERO,
                };
                let give = Money { at, cur: Some(give), amount: (*amount - *given).max(Decimal::ZERO), coming: Decimal::ZERO };
                vec![give, Money { at, cur: Some(take), amount: *got + expect, coming: expect }]
            }
            Self::Done { .. } | Self::Manual { .. } => vec![],
        }
    }

    /// Чего часть ждёт от человека; None — справится бот или часть закончена. Ошибок нет.
    pub fn human(&self) -> Option<Human<'_>> {
        match self {
            Self::NotReturned { amount, at, cur, why, result_at_failure, .. } => {
                Some(Human { at, cur: cur.as_deref(), amount: *amount, why, result: *result_at_failure })
            }
            Self::Converting { amount, given, give, at, step: Swap::Human { why, .. } | Swap::Sent { ask: Some(why), .. } | Swap::Refused { why, wait: WaitFor::Person }, .. } => {
                Some(Human { at, cur: Some(give), amount: (*amount - *given).max(Decimal::ZERO), why, result: None })
            }
            Self::Converting { step: Swap::Ready { .. } | Swap::Sent { ask: None, .. } | Swap::Refused { .. }, .. } => None,
            Self::Pending { .. } | Self::Retrying { .. } | Self::Done { .. } | Self::Manual { .. } => None,
        }
    }

    /// Доступна ли кнопка. Ошибок нет.
    pub fn can_press(&self, b: Button) -> bool {
        match self {
            Self::NotReturned { .. } => b == Button::Return,
            Self::Retrying { .. } => b == Button::Retry,
            Self::Pending { .. } | Self::Converting { .. } | Self::Done { .. } | Self::Manual { .. } => false,
        }
    }

    /// Состояние части для текста. Ошибок нет.
    pub fn label(&self) -> Label<'_> {
        match self {
            Self::Pending { amount, from, to, .. } => Label::Going { amount: *amount, from, to },
            Self::Retrying { amount, from, to, tries, why, .. } => Label::Waits { amount: *amount, from, to, tries: *tries, why },
            Self::Converting { amount, give, take, at, to, given, got, step, .. } => {
                Label::Swaps { left: (*amount - *given).max(Decimal::ZERO), give, got: *got, take, at, to, step }
            }
            Self::Done { amount, credited, from, to, .. } => Label::Back { amount: *amount, credited: *credited, from, to },
            Self::NotReturned { amount, at, why, .. } => Label::Lost { amount: *amount, at, why },
            Self::Manual { amount, credited, at, to, .. } => Label::ByHand { amount: *amount, credited: *credited, at, to },
        }
    }
}
