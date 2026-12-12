//! Файл: gateway/fund_book_types.rs
//! Что делает: типы книги денег сделки на внутренних счетах биржи (решение 518): ключ записи, шаг, куда идут деньги.
//! Шаг — где сейчас лежат деньги этой сделки (части) на этой бирже и какой ответ биржи это подтвердил.
//! Кто вызывает: gateway/fund_book.rs (книга), fund_book_run.rs (обёртка перевода), core/fund_book_flush.rs (база),
//! core/fund_book_rows.rs (записи «Ручного управления»).
//! От чего зависит: serde, rust_decimal.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Ключ записи: перегон (сделка, часть или нога зачисления), биржа, монета.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    /// Владелец денег: сделка (часть возврата — сделка, площадка части — в venue), «<сделка>:in» — нога зачисления
    /// на торговый счёт, «m<мс>» — ручной перевод без сделки.
    pub relay: String,
    pub venue: String,
    pub ticker: String,
}

impl Key {
    /// id записи для базы и экрана: «<relay>@<venue>@<ticker>». Ошибок нет.
    pub fn id(&self) -> String {
        format!("{}@{}@{}", self.relay, self.venue, self.ticker)
    }

    /// Обратный разбор id. Возвращает: ключ или None (формат не тот). Ошибок нет.
    pub fn parse(id: &str) -> Option<Key> {
        let mut it = id.rsplitn(3, '@');
        let ticker = it.next()?.to_string();
        let venue = it.next()?.to_string();
        let relay = it.next()?.to_string();
        Some(Key { relay, venue, ticker })
    }

    /// Ручной перевод без сделки (ключа сделки нет): запись помнит перевод, но деньги не «чьи-то».
    pub fn is_manual(&self) -> bool {
        self.relay.starts_with('m') && self.relay[1..].chars().all(|c| c.is_ascii_digit())
    }
}

/// Куда идёт перевод: на счёт вывода (перед выводом) или на торговый (зачисление, ручное «на торговый»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dest {
    WithdrawAcc,
    TradingAcc,
}

/// Отправленный перевод: что просили, свой ID запроса (если биржа его принимает), время отправки t0 (мс), счета.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub asked: Decimal,
    /// clientId / clientOid / transferId запроса; пусто — у биржи своего ID нет.
    pub client_id: String,
    pub at: i64,
    pub from: String,
    pub to: String,
    pub dest: Dest,
}

/// Шаг денег записи.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// POST перевода отправлен, ответа ещё нет; prev — шаг до него (определённый отказ возвращает его).
    Moving { sent: Sent, prev: Option<Box<Step>> },
    /// Успех перевода на счёт вывода: ВСЯ сумма там (решение 518). op_id — ID операции биржи.
    OnWithdrawAcc { amount: Decimal, op_id: String, at: i64 },
    /// Успех перевода на торговый: вся сумма там, ждёт продажи сделки.
    OnTradingAcc { amount: Decimal, op_id: String, at: i64 },
    /// Вывод отправлен; wid_key — своя метка вывода (remark / clientId / clientOid), записана ДО POST.
    /// req — запрос вывода ядра (JSON) для сверки по метке после перезапуска (контракт resolve_withdraw).
    Withdrawing {
        amount: Decimal,
        op_id: String,
        wid_key: String,
        at: i64,
        prev: Option<Box<Step>>,
        #[serde(default)]
        req: Option<serde_json::Value>,
    },
    /// Итог неизвестен — деньги этой записи не двигаются до сверки (поиск в истории или человек).
    Unknown { last: Box<Step>, why: String },
    /// Закрыто (надгробие): вывод принят, продажа приняла деньги, сделка закрыта, человек сверил.
    Done,
}

impl Step {
    /// Сколько денег записи лежит на счёте (OnWithdrawAcc / Withdrawing / OnTradingAcc), иначе 0. Ошибок нет.
    pub fn owned(&self) -> Decimal {
        match self {
            Step::OnWithdrawAcc { amount, .. }
            | Step::OnTradingAcc { amount, .. }
            | Step::Withdrawing { amount, .. } => *amount,
            _ => Decimal::ZERO,
        }
    }

    /// Шаг занят операцией или неизвестен — новая операция по ключу не начинается (единственный владелец).
    pub fn busy(&self) -> bool {
        matches!(self, Step::Moving { .. } | Step::Withdrawing { .. } | Step::Unknown { .. })
    }

    /// Человеческое имя шага для экрана и журнала. Ошибок нет.
    pub fn title(&self) -> String {
        match self {
            Step::Moving { sent, .. } => format!("перевод {} {} → {} отправлен", sent.asked, sent.from, sent.to),
            Step::OnWithdrawAcc { amount, op_id, .. } => format!("{amount} на счёте вывода (операция {op_id})"),
            Step::OnTradingAcc { amount, op_id, .. } => format!("{amount} на торговом счёте (операция {op_id})"),
            Step::Withdrawing { amount, wid_key, .. } => format!("вывод {amount} отправлен (метка {wid_key})"),
            Step::Unknown { last, why } => format!("итог неизвестен: {why}; последний шаг — {}", last.title()),
            Step::Done => "закрыто".into(),
        }
    }
}

/// Снимок для базы: шаг и его номер версии (глобальный, только растёт).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snap {
    pub ver: u64,
    pub step: Step,
}
