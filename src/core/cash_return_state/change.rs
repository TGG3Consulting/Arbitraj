//! Файл: core/cash_return_state/change.rs
//! Что делает: решение 770 — обмен части возврата отдельной записью (Change): обмен (core/cash_swap) читает и правит её, а не варианты состояния — их называет
//! только cash_return_state* (сторож tests/return_state_guard_770.rs). Отсюда же — чем обмен кончается: вывод впереди (Pending, `unasked`) или часть вернулась (Done).
//! Account — отпечаток счёта биржи, на котором ставился ордер: после смены ключа ответ «ордера нет» ничего не доказывает. Хранится только отпечаток от отпечатка и ID
//! ордера: сам отпечаток ключа в запись сделки и журнал не попадает; на экран и в выгрузки не уходит и он (shown).
//! Кто вызывает: core/cash_swap/*; shown — ledger_now.rs, cash_accepted.rs (живой поток), api/core_api.rs. От чего зависит: cash_return_state.rs, converting.rs, gateway/cash_signer.rs (fingerprint). Настройки: нет.

use std::borrow::Cow;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_return_parts::Spot;
use crate::core::deal::Deal;
use crate::core::types::VenueId;

use super::{Swap, SwapDone, UsdtReturn};

/// На каком счёте ставился ордер обмена.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Account(String);

impl Account {
    /// Принимает: отпечаток счёта от биржи (Venue::swap_account), ID ордера. Ошибок нет.
    pub fn of(print: &str, order: &str) -> Account {
        Account(crate::gateway::cash_signer::fingerprint(&format!("{order}|{print}")))
    }
}

impl std::fmt::Debug for Account {
    /// Значение не печатается.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Account(…)")
    }
}

/// Прежний ордер обмена, о котором по нажатию человека решили «его не было» (core/cash_swap/hand.rs): учёт больше не ждёт его, а бот ищет дальше — найдётся, скажет.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prior {
    /// Место части: площадка-отправитель и номер.
    pub from: VenueId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    /// Где меняли и что на что.
    pub at: VenueId,
    pub give: String,
    pub take: String,
    /// Номер ордера обмена (Change.n) и сколько к нему уже было отдано: с тех пор ничего не отдано — нового итога ещё нет.
    pub n: u32,
    pub given: Decimal,
    /// Сам отправленный ордер: запрос, «чем найти», время, окно, счёт.
    pub sent: Swap,
    /// Уходы с кошелька, о которых человек сказал «это не обмен»: второй раз о них не спрашивают.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<String>,
    /// Доказать было нечем: человек проверил сам.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sure: bool,
    /// Биржа отклоняет повтор ID: следующий ордер ставят с прежним.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same_id: bool,
    pub by: String,
}

/// Последний обмен части кошельком DEX, который уже в учёте: его блок. Уход валюты с кошелька в нём — законный (core/cash_swap/proof.rs). Лежит в снимке валют (Deal.cash), а не в части: сделка едет по пути
/// продажи по значению, и каждый её байт ложится на стек.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Swapped {
    pub from: VenueId,
    /// Где меняли: номера блоков у сетей свои.
    pub at: VenueId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    pub block: u64,
}

impl Prior {
    /// Место части. Ошибок нет.
    pub fn spot(&self) -> Spot {
        Spot { at: self.from.clone(), no: self.no }
    }
}

/// Сделка для экрана, живого потока и выгрузок: без отпечатка счёта — он нужен только базе. Прятать нечего — та же сделка, без копии. Ошибок нет.
pub fn shown(d: &Deal) -> Cow<'_, Deal> {
    let named = |s: &Swap| matches!(s, Swap::Sent { account: Some(_), .. });
    let has = |p: &UsdtReturn| p.swap().is_some_and(|c| named(&c.step));
    let prior = d.cash.as_ref().is_some_and(|c| c.priors.iter().any(|x| named(&x.sent)));
    if !prior && d.usdt_return.iter().chain(&d.usdt_return_parts).all(|p| !has(p)) {
        return Cow::Borrowed(d);
    }
    let mut copy = d.clone();
    for p in copy.usdt_return.iter_mut().chain(&mut copy.usdt_return_parts) {
        if let UsdtReturn::Converting { step: Swap::Sent { account, .. }, .. } = p {
            *account = None;
        }
    }
    for x in copy.cash.iter_mut().flat_map(|c| &mut c.priors) {
        if let Swap::Sent { account, .. } = &mut x.sent {
            *account = None;
        }
    }
    Cow::Owned(copy)
}

/// Обмен части: поля — как у UsdtReturn::Converting.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub amount: Decimal,
    pub give: String,
    pub take: String,
    pub at: VenueId,
    pub from: VenueId,
    pub to: VenueId,
    pub cur: Option<String>,
    pub no: Option<u32>,
    pub after: bool,
    pub given: Decimal,
    pub got: Decimal,
    pub fee: Decimal,
    pub n: u32,
    pub burnt: u32,
    pub step: Swap,
}

impl UsdtReturn {
    /// Обмен начат, ордера ещё нет. Принимает: сумму, что отдаём и что берём, место части, куда она едет (туда же, где лежит, — обмен на месте). Ошибок нет.
    pub fn change(amount: Decimal, (give, take): (&str, &str), spot: &Spot, to: VenueId) -> UsdtReturn {
        UsdtReturn::Converting {
            amount,
            give: give.to_string(),
            take: take.to_string(),
            at: spot.at.clone(),
            from: spot.at.clone(),
            to,
            cur: Some(take.to_string()),
            no: spot.no,
            after: false,
            given: Decimal::ZERO,
            got: Decimal::ZERO,
            fee: Decimal::ZERO,
            n: 0,
            burnt: 0,
            step: Swap::Ready { why: None },
        }
    }

    /// Обмен пришедшего на получателе `to`: ордера ещё нет. Принимает: зачисленное, что отдаём и что берём, место части (отправитель), получателя. Ошибок нет.
    pub fn change_here(amount: Decimal, pair: (&str, &str), spot: &Spot, to: VenueId) -> UsdtReturn {
        let mut state = Self::change(amount, pair, spot, to.clone());
        if let Self::Converting { at, after, .. } = &mut state {
            (*at, *after) = (to, true);
        }
        state
    }

    /// Маршрута пока нет: деньги на месте, вывода не просили. Принимает: сумму, валюту, место части, куда. Ошибок нет.
    pub fn later(amount: Decimal, cur: &str, spot: &Spot, to: VenueId) -> UsdtReturn {
        UsdtReturn::Pending { amount, from: spot.at.clone(), to, cur: Some(cur.to_string()), no: spot.no, unasked: true }
    }

    /// Вывода этой части ещё не просили (обмен до него закончен или маршрута пока нет): сумма и куда. None — не так. Ошибок нет.
    pub fn unasked(&self) -> Option<(Decimal, &VenueId)> {
        match self {
            Self::Pending { amount, to, unasked: true, .. } => Some((*amount, to)),
            Self::Pending { .. } | Self::Retrying { .. } | Self::Converting { .. } | Self::Done { .. } | Self::NotReturned { .. } | Self::Manual { .. } => None,
        }
    }

    /// Законченные обмены вернувшейся части; у остальных их держат шаги сделки (DealCash.steps). Ошибок нет.
    pub fn swaps(&self) -> &[SwapDone] {
        match self {
            Self::Done { swaps, .. } => swaps,
            Self::Pending { .. } | Self::Retrying { .. } | Self::Converting { .. } | Self::NotReturned { .. } | Self::Manual { .. } => &[],
        }
    }

    /// Обмен этой части; None — часть сейчас не меняется. Ошибок нет.
    pub fn swap(&self) -> Option<Change> {
        match self {
            Self::Converting { amount, give, take, at, from, to, cur, no, after, given, got, fee, n, burnt, step } => Some(Change {
                amount: *amount,
                give: give.clone(),
                take: take.clone(),
                at: at.clone(),
                from: from.clone(),
                to: to.clone(),
                cur: cur.clone(),
                no: *no,
                after: *after,
                given: *given,
                got: *got,
                fee: *fee,
                n: *n,
                burnt: *burnt,
                step: step.clone(),
            }),
            Self::Pending { .. } | Self::Retrying { .. } | Self::Done { .. } | Self::NotReturned { .. } | Self::Manual { .. } => None,
        }
    }
}

impl From<Change> for UsdtReturn {
    fn from(x: Change) -> Self {
        let Change { amount, give, take, at, from, to, cur, no, after, given, got, fee, n, burnt, step } = x;
        Self::Converting { amount, give, take, at, from, to, cur, no, after, given, got, fee, n, burnt, step }
    }
}

impl Change {
    /// Место части. Ошибок нет.
    pub fn spot(&self) -> Spot {
        Spot { at: self.from.clone(), no: self.no }
    }

    /// Сколько ещё отдать. Ошибок нет.
    pub fn left(&self) -> Decimal {
        (self.amount - self.given).max(Decimal::ZERO)
    }

    /// Итог обмена для записи; остаток, меньше шага ордера, лежит на бирже в отданной валюте. Ошибок нет.
    pub fn done(&self) -> SwapDone {
        let rest = self.left();
        SwapDone {
            at: self.at.clone(),
            give: self.give.clone(),
            take: self.take.clone(),
            given: self.given,
            got: self.got,
            fee: self.fee,
            rest: (!rest.is_zero()).then_some(rest),
        }
    }

    /// Есть ли после обмена вывод: обмен до вывода, и деньги ещё не там, куда едут. Ошибок нет.
    pub fn goes_on(&self) -> bool {
        !self.after && self.from != self.to
    }

    /// Обмен до вывода закончен: дальше уходит полученное, вывода ещё не просили. Ошибок нет.
    pub fn withdraw(self) -> UsdtReturn {
        UsdtReturn::Pending { amount: self.got, from: self.from, to: self.to, cur: Some(self.take), no: self.no, unasked: true }
    }

    /// Обмена не будет, ничего не отдано: уходит то, что есть, вывода ещё не просили. Ошибок нет.
    pub fn as_is(self) -> UsdtReturn {
        UsdtReturn::Pending { amount: self.amount, from: self.from, to: self.to, cur: Some(self.give), no: self.no, unasked: true }
    }

    /// Последний обмен закончен — часть вернулась. Принимает: затраты этого обмена в валюте сети. Ошибок нет.
    pub fn back(self, cost: Decimal) -> UsdtReturn {
        let swap = self.done();
        let rest = swap.rest.map(|sum| (self.give, sum));
        UsdtReturn::Done {
            amount: self.got,
            credited: self.got,
            from: self.from,
            to: self.to,
            sent: None,
            fee_usd: None,
            cur: Some(self.take),
            no: self.no,
            cost: Some(cost),
            swaps: vec![swap],
            rest,
        }
    }
}
