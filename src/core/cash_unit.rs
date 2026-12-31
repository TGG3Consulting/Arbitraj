//! Файл: core/cash_unit.rs
//! Что делает: решение 770 — перевод суммы из одной валюты биржи в валюту сети D: сумма × K(валюта) / K(D), K — цена одной единицы валюты в
//! USDT на этой бирже (С11), K(USDT) = 1. Валюта и есть D — сумма как есть, без умножения. Арифметики перевода больше нигде нет.
//! Rates — курсы одного расчёта: снимок памяти cash_rate.rs или курсы входа сделки (Deal.cash.k). K сменился посреди расчёта — обе стороны
//! посчитаны по прежнему. Курса нет — ошибка с биржей и валютой, а не 1:1.
//! Unit::ratio — то же по подписи валюты пары (Cash): множитель берёт дверь ask.rs, она же им умножает цены, уровни и комиссии.
//! Кто вызывает: core/cash_rate.rs (stops, unit), дверь ask.rs, dirctx.rs, deal_cash.rs (факт сделки); просадка — пакет П5.2.
//! От чего зависит: core/types, core/deal_cash.rs, settings/venue_quotes.rs (K_MEASURE).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{Cash, Main, Mains, Unit, VenueId};
use crate::settings::venue_quotes::{self, K_MEASURE};

use super::cash_rate::{Rate, Table};
use super::deal_cash::DealCash;

/// Курса валюты на бирже нет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRate {
    pub venue: VenueId,
    pub cur: String,
    /// Валюта сети — когда K у биржи и не будет: списка валют у неё нет, а основная валюта `cur` — другая.
    pub net: Option<String>,
}

impl std::fmt::Display for NoRate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let venue = crate::notify::human::venue(&self.venue.0);
        match &self.net {
            None => write!(f, "нет K для {} на {venue}", self.cur),
            Some(net) => write!(f, "основная валюта биржи {venue} — {}, а не валюта сети {net}", self.cur),
        }
    }
}

/// Курсы одного расчёта и валюта сети, в которой он идёт. Дешёво клонируется.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rates {
    d: String,
    table: Arc<Table>,
}

impl Rates {
    /// Принимает: валюту сети, снимок курсов (cash_rate.rs now). Ошибок нет.
    pub fn new(d: &str, table: Arc<Table>) -> Rates {
        Rates { d: d.to_string(), table }
    }

    /// Курсы идущей сделки — те, по которым она вошла. Принимает: снимок валют сделки. Ошибок нет.
    pub fn of_deal(cash: &DealCash) -> Rates {
        let mut table: Table = HashMap::new();
        for r in &cash.k {
            let rate = Rate { k: r.k, manual: r.manual, at: r.at, from: "вход сделки".into(), was: None };
            table.entry(r.venue.clone()).or_default().insert(r.cur.clone(), rate);
        }
        Rates::new(&cash.unit, Arc::new(table))
    }

    /// Валюта сети. Ошибок нет.
    pub fn d(&self) -> &str {
        &self.d
    }

    /// Все курсы одной биржи по порядку валют. Ошибок нет.
    pub fn of(&self, venue: &VenueId) -> Vec<(String, Rate)> {
        let mut all: Vec<_> = self.table.get(venue).into_iter().flatten().map(|(c, r)| (c.clone(), r.clone())).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// Курсы сделки `self` и курсы `fresh` тех бирж, которых в ней нет: на них она не торговала. Ошибок нет.
    pub fn over(self, fresh: &Table) -> Rates {
        let mut table = fresh.clone();
        table.extend(self.table.iter().map(|(v, m)| (v.clone(), m.clone())));
        Rates { d: self.d, table: Arc::new(table) }
    }

    /// Те же курсы, и у площадки `venue` — строки биржи `from`: у кошелька DEX своих K нет (deal_cash.rs source — то же правило). Ошибок нет.
    pub(super) fn also(self, venue: &VenueId, from: &VenueId) -> Rates {
        let Some(rows) = self.table.get(from).cloned() else { return self };
        let mut table = Table::clone(&self.table);
        table.entry(venue.clone()).or_insert(rows);
        Rates { d: self.d, table: Arc::new(table) }
    }

    /// K валюты на бирже. Ошибки: NoRate.
    fn k(&self, venue: &VenueId, cur: &str) -> Result<Decimal, NoRate> {
        if cur == K_MEASURE {
            return Ok(Decimal::ONE);
        }
        let rate = self.table.get(venue).and_then(|m| m.get(cur));
        rate.map(|r| r.k).ok_or_else(|| NoRate { venue: venue.clone(), cur: cur.to_string(), net: None })
    }

    /// Множитель перевода из валюты в D. None — валюта и есть D: умножения нет. Ошибки: NoRate — нет K валюты или самой D.
    pub fn ratio(&self, venue: &VenueId, cur: &str) -> Result<Option<Decimal>, NoRate> {
        if cur == self.d {
            return Ok(None);
        }
        let (from, to) = (self.k(venue, cur)?, self.k(venue, &self.d)?);
        // K больше нуля: ввод человека проверен настройкой, стакан — cash_rate_job.rs.
        Ok(Some(from / to))
    }
}

/// Сумма в валюте сети. Принимает: сумму, биржу, валюту суммы, курсы расчёта. Ошибки: NoRate.
pub fn to_unit(amount: Decimal, venue: &VenueId, cur: &str, rates: &Rates) -> Result<Decimal, NoRate> {
    Ok(match rates.ratio(venue, cur)? {
        None => amount,
        Some(x) => amount * x,
    })
}

impl Unit {
    /// Единица идущей сделки: её курсы входа и её основные валюты. Площадки, которой в снимке нет (цель перегона, источник цены третьей
    /// монеты), — нынешние. Принимает: снимок валют сделки, основные валюты площадок, память K. Ошибок нет.
    pub fn of_deal(cash: &DealCash, base: Arc<Mains>, fresh: &Table) -> Unit {
        let mut own = Mains::clone(&base);
        for (v, name) in &cash.main {
            let listed = base.get(v).is_some_and(|m| m.listed);
            own.insert(v.clone(), Main { name: name.clone(), listed });
        }
        Unit { rates: Rates::of_deal(cash).over(fresh), base: Arc::new(own) }
    }

    /// Валюта сети. Ошибок нет.
    pub fn d(&self) -> &str {
        self.rates.d()
    }

    /// Основная валюта площадки. Ошибки: NoRate — не задана: ни прочесть подпись, ни поставить её нельзя.
    fn main(&self, venue: &VenueId) -> Result<&str, NoRate> {
        let main = self.base.get(venue).map(|m| m.name.as_str());
        main.ok_or_else(|| NoRate { venue: venue.clone(), cur: "основной валюты".into(), net: None })
    }

    /// Тикер валюты пары на площадке. Ошибки: NoRate — у площадки не задана основная валюта.
    pub fn name<'a>(&'a self, venue: &VenueId, cash: &'a Cash) -> Result<&'a str, NoRate> {
        match cash {
            Cash::Base => self.main(venue),
            Cash::Named(t) => Ok(t),
            Cash::Token(x) => Ok(&x.0),
        }
    }

    /// Множитель перевода из валюты пары в D. None — она и есть D: умножения нет. Ошибки: NoRate; у биржи без списка валют — с причиной
    /// «основная валюта не валюта сети»: K у неё не появится.
    pub fn ratio(&self, venue: &VenueId, cash: &Cash) -> Result<Option<Decimal>, NoRate> {
        let cur = self.name(venue, cash)?;
        self.rates.ratio(venue, cur).map_err(|no| match self.base.get(venue) {
            Some(m) if cash.is_base() && !m.listed => NoRate { cur: cur.to_string(), net: Some(self.d().to_string()), ..no },
            _ => no,
        })
    }

    /// Подпись валюты сети на этой площадке: ею помечено всё, что уже переведено. Ошибки: NoRate — основная валюта площадки не задана.
    pub fn label(&self, venue: &VenueId) -> Result<Cash, NoRate> {
        Ok(venue_quotes::label(self.main(venue)?, self.d()))
    }
}
