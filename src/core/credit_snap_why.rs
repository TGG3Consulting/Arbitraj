//! Файл: core/credit_snap_why.rs
//! Что делает: почему снимок посторонних монет (credit_base.rs) не записан — виды причин и их текст.
//! - locked > 0 на торговом счёте (монеты вывода у биржи, ордер, маржа — чьи, не доказано);
//! - через счёт уходят выводы, засчитанные по блокчейну и ещё не закрытые биржей (chain_open.rs, решение 524);
//! - ответ баланса пришёл после принятия вывода (Late);
//! - решение 681: прежнее общее «неоднозначно» разделено — монеты других сделок в пути с их ID (Way), продажа с неизвестным
//!   исходом, счёт занят, баланс не прочитан, учёт изменился за время чтения.
//!
//! Кто вызывает: credit_snap.rs (отдаёт дальше), credit_base.rs, credit_return_base.rs. От чего зависит: chain_open.rs (Seen),
//! gateway/errors.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::gateway::errors::ErrorCode;

use super::chain_open::Seen;

/// Почему снимка нет.
#[derive(Debug, Clone, PartialEq)]
pub enum NoSnap {
    /// На торговом счёте locked этой монеты.
    Locked(Decimal),
    /// Самой сделки нет в учёте.
    Ambiguous,
    /// Решение 681: через счёт идут монеты других сделок (ID — в Way).
    Way(Way),
    /// Решение 681: продажа другой сделки на этом счёте с неизвестным исходом.
    SaleUnsure,
    /// Решение 681: счёт занят продажей или сверкой.
    Busy,
    /// Решение 681: баланс не прочитан: код ошибки шлюза (None — ошибка ядра) и полный текст — только журналу (full).
    Unread(Option<ErrorCode>, String),
    /// Решение 681: учёт сделок изменился за время чтения.
    Shifted,
    /// Через счёт уходят выводы, засчитанные по блокчейну, биржа их ещё не закрыла (решение 524).
    ChainOpen(Vec<Seen>),
    /// Ответ баланса пришёл после принятия вывода.
    Late,
}

/// Решение 681: чьи монеты на счёте не доказаны — ID сделок.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Way {
    /// Едут сюда.
    pub here: Vec<String>,
    /// Готовят возврат сюда, но прежние выводы монеты (open) биржа не закрыла.
    pub prep: Vec<String>,
    /// С остатком «не присвоено».
    pub rests: Vec<String>,
    /// Уходят отсюда.
    pub leaving: Vec<String>,
    pub open: Vec<Seen>,
}

/// Открытые выводы словами. Ошибок нет.
fn open_text(v: &[Seen]) -> String {
    let one = |s: &Seen| {
        let until = s.until.format("%H:%M:%S UTC");
        format!("{}: {} {} (сделка {}, срок записи до {until})", s.venue_ref, s.qty, s.ticker, s.deal)
    };
    v.iter().map(one).collect::<Vec<_>>().join("; ")
}

impl Way {
    /// Части текста: (что, ID через запятую) — только непустые. Ошибок нет.
    fn text(&self) -> String {
        let ids = [
            ("в пути сюда сделки", &self.here),
            ("готовят возврат сюда, а прежние выводы биржа не закрыла, сделки", &self.prep),
            ("остаток не присвоен у", &self.rests),
            ("уходят отсюда сделки", &self.leaving),
        ];
        let mut out: Vec<String> =
            ids.iter().filter(|x| !x.1.is_empty()).map(|(t, v)| format!("{t} {}", v.join(", "))).collect();
        if !self.open.is_empty() {
            out.push(format!("открытые выводы {}", open_text(&self.open)));
        }
        out.join("; ")
    }
}

impl NoSnap {
    /// Решение 681: вид причины и ID сделок — без чисел и текста ошибки: каждая причина пишется в журнал один раз за ожидание, а не
    /// на каждом чтении (credit_return_base.rs). Ошибок нет.
    pub fn key(&self) -> String {
        match self {
            NoSnap::Way(w) => format!("way {:?} {:?} {:?} {:?}", w.here, w.prep, w.rests, w.leaving),
            NoSnap::ChainOpen(v) => format!("open {:?}", v.iter().map(|s| &s.deal).collect::<Vec<_>>()),
            NoSnap::Locked(_) => "locked".into(),
            NoSnap::Unread(..) => "unread".into(),
            other => format!("{other:?}"),
        }
    }

    /// Решение 681: полный текст ошибки баланса — для данных строки журнала; в хронологию и Telegram идёт короткий text.
    /// Возвращает: None — причина не в балансе. Ошибок нет.
    pub fn full(&self) -> Option<&str> {
        match self {
            NoSnap::Unread(_, e) => Some(e),
            _ => None,
        }
    }

    /// Что делает: причина словами. Принимает: тикер. Возвращает: текст. Ошибок нет.
    pub fn text(&self, ticker: &str) -> String {
        match self {
            NoSnap::Locked(x) => format!("locked {x} {ticker} на торговом счёте"),
            NoSnap::Ambiguous => "сделки нет в учёте".into(),
            NoSnap::Way(w) => w.text(),
            NoSnap::SaleUnsure => "продажа другой сделки с неизвестным исходом".into(),
            NoSnap::Busy => "счёт занят продажей или сверкой".into(),
            NoSnap::Unread(Some(c), _) => format!("баланс не прочитан ({c:?})"),
            NoSnap::Unread(None, _) => "баланс не прочитан".into(),
            NoSnap::Shifted => "учёт сделок изменился за время чтения".into(),
            NoSnap::ChainOpen(v) => format!("через счёт уходят выводы {}, биржа их ещё не закрыла", open_text(v)),
            NoSnap::Late => "ответ баланса пришёл после принятия вывода".into(),
        }
    }
}
