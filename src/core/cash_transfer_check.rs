//! Файл: core/cash_transfer_check.rs
//! Что делает: решение 176 — типы ручного перевода USDT и проверка суммы (вынесено из cash_transfer_plan.rs — размер
//! файла): конец перевода (биржа или кошелёк DEX), сводка «сколько уйдёт / комиссия / дойдёт» и её JSON, пределы суммы и
//! чистая проверка: больше нуля, не больше «можно вывести», не меньше минимума вывода, дойдёт не меньше минимума депозита;
//! минимум депозита получателя: у автоматических путей должен быть известен (ревью t163 Н5, deposit_min_known); у ручного
//! перевода неизвестный — 0 с предупреждением до подтверждения (решение 589, deposit_min_manual).
//! Кто вызывает: core/cash_transfer_plan.rs (quote), core/cash_transfer.rs, core/cash_sources.rs, api/cash_transfer.rs,
//! notify/ctl/*.
//! От чего зависит: core/types (VenueId, DexAccountId), rust_decimal.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::core::types::{DexAccountId, VenueId};

/// Конец перевода: площадка и (у DEX) кошелёк.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub venue: VenueId,
    pub wallet: Option<DexAccountId>,
}

impl End {
    /// Ключ конца: «биржа» или «dex/кошелёк» — метка «идёт перевод» и экраны. Ошибок нет.
    pub fn key(&self) -> String {
        match &self.wallet {
            Some(w) => format!("{}/{}", self.venue.0, w.0),
            None => self.venue.0.clone(),
        }
    }
}

/// Сводка перевода: сколько уйдёт, комиссия, сколько дойдёт.
#[derive(Debug, Clone)]
pub struct Quote {
    pub from: End,
    pub to: End,
    pub ticker: String,
    /// Название сети перевода у отправителя (сеть монеты: venue.bsc_network или сеть другой площадки DEX).
    pub network: String,
    /// Свободно котируемой монеты (venue.quote_asset) на отправителе сейчас.
    pub available: Decimal,
    /// Можно вывести (свободно минус удержания биржи, решение 166).
    pub withdrawable: Decimal,
    /// Сумма вывода (вниз до точности вывода биржи).
    pub amount: Decimal,
    /// Комиссия вывода в монете перевода; None — отправитель кошелёк DEX (платит газ газовой монетой сети, dex.gas_ticker).
    pub fee: Option<Decimal>,
    /// Наименьшая сумма вывода (минимум вывода отправителя; минимум депозита получателя — на «дойдёт»).
    pub min: Decimal,
    pub arrives: Decimal,
    /// Пометка: удержания биржи или «биржа не сообщает удержаний».
    pub note: Option<String>,
    /// Решение 589: предупреждение до подтверждения — биржа-получатель не сообщила минимум депозита. None — известен.
    pub warn: Option<String>,
    /// Решение 533: слово сети перевода для подписей (сеть монеты перевода; старая база без сети — «BSC», как раньше).
    pub net: String,
    /// Решение 533: монета газа сети перевода (dex.gas_ticker площадки DEX этой сети); None — не задана.
    pub gas: Option<String>,
}

impl Quote {
    /// JSON для интерфейса. Ошибок нет.
    pub fn to_json(&self) -> Value {
        json!({ "from": self.from.key(), "to": self.to.key(), "ticker": self.ticker, "network": self.network,
            "available": self.available, "withdrawable": self.withdrawable, "amount": self.amount, "fee": self.fee,
            "min": self.min, "arrives": self.arrives, "note": self.note, "warn": self.warn, "net": self.net, "gas": self.gas })
    }
}

/// Пределы суммы перевода: можно вывести, минимум вывода, комиссия вывода, минимум депозита получателя.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub withdrawable: Decimal,
    pub min: Decimal,
    pub fee: Decimal,
    pub deposit_min: Decimal,
}

/// Проверка суммы (чистая функция): больше нуля, не больше «можно вывести», не меньше минимума вывода, дойдёт больше
/// нуля и не меньше минимума депозита. Принимает: сумму, пределы, тикер, (откуда, куда) для текста.
/// Возвращает: сколько дойдёт. Ошибки: текст причины.
pub fn check_amount(
    amount: Decimal,
    l: &Limits,
    t: &str,
    (from, to): (&str, &str),
) -> Result<Decimal, String> {
    let arrives = amount - l.fee;
    if amount <= Decimal::ZERO {
        return Err(format!(
            "сумма — ноль: можно вывести {} {t}",
            l.withdrawable.round_dp(4)
        ));
    }
    if amount > l.withdrawable {
        return Err(format!(
            "{amount} {t} больше, чем можно вывести: {} {t}",
            l.withdrawable.round_dp(4)
        ));
    }
    if amount < l.min {
        return Err(format!(
            "{amount} {t} меньше минимума вывода {from}: {} {t}",
            l.min
        ));
    }
    if arrives <= Decimal::ZERO || arrives < l.deposit_min {
        return Err(format!(
            "дойдёт {} {t} — меньше минимума депозита {to}: {} {t}",
            arrives.round_dp(4),
            l.deposit_min
        ));
    }
    Ok(arrives)
}

/// Ревью t163 Н5: минимум депозита получателя из справочника сетей. Неизвестен (None — биржа не сообщила, а «минимума
/// нет» человек не задал: venue.deposit_min_absent_ok) — не переводим вслепую, как расчёт сделки (решение 35).
/// Принимает: площадку получателя, тикер, сеть, минимум из справочника. Возвращает: минимум. Ошибка — текст причины.
pub fn deposit_min_known(
    to: &str,
    t: &str,
    net: &str,
    min: Option<Decimal>,
) -> Result<Decimal, String> {
    min.ok_or_else(|| {
        format!("{to}: минимум депозита {t} ({net}) неизвестен — не переводим вслепую (venue.deposit_min_absent_ok)")
    })
}

/// Решение 589 (ответ владельца 23.12.2026): ручной перевод при неизвестном минимуме депозита не отказывает — минимум 0 и
/// предупреждение, которое человек видит до подтверждения. Известный минимум — как есть, без предупреждения. Автоматические
/// пути (расчёт сделки, возврат выручки) сюда не ходят. Принимает: как deposit_min_known. Возвращает: (минимум,
/// предупреждение). Ошибок нет.
pub fn deposit_min_manual(to: &str, t: &str, net: &str, min: Option<Decimal>) -> (Decimal, Option<String>) {
    match min {
        Some(m) => (m, None),
        None => (
            Decimal::ZERO,
            Some(format!(
                "Минимум депозита {t} ({net}) биржа {to} не сообщила: сумму меньше минимума она может не зачислить"
            )),
        ),
    }
}
