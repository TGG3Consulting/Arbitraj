//! Файл: core/cash_unit.rs
//! Что делает: решение 770 — перевод суммы из одной валюты биржи в валюту сети D: сумма × K(валюта) / K(D), K — цена одной единицы валюты в
//! USDT на этой бирже (С11), K(USDT) = 1. Валюта и есть D — сумма как есть, без умножения. Арифметики перевода больше нигде нет.
//! Rates — курсы одного расчёта: снимок памяти cash_rate.rs или курсы входа сделки (Deal.cash.k). K сменился посреди расчёта — обе стороны
//! посчитаны по прежнему. Курса нет — ошибка с биржей и валютой, а не 1:1.
//! Кто вызывает: core/cash_rate.rs (stops); дверь ask.rs, факт сделки, просадка — пакеты П4.1, П8.1, П5.2.
//! От чего зависит: core/types, core/deal_cash.rs, settings/venue_quotes.rs (K_MEASURE).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::settings::venue_quotes::K_MEASURE;

use super::cash_rate::{Rate, Table};
use super::deal_cash::DealCash;

/// Курса валюты на бирже нет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRate {
    pub venue: VenueId,
    pub cur: String,
}

impl std::fmt::Display for NoRate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "нет K для {} на {}", self.cur, crate::notify::human::venue(&self.venue.0))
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

    /// K валюты на бирже. Ошибки: NoRate.
    fn k(&self, venue: &VenueId, cur: &str) -> Result<Decimal, NoRate> {
        if cur == K_MEASURE {
            return Ok(Decimal::ONE);
        }
        let rate = self.table.get(venue).and_then(|m| m.get(cur));
        rate.map(|r| r.k).ok_or_else(|| NoRate { venue: venue.clone(), cur: cur.to_string() })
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
