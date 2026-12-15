//! Файл: replay/sides.rs
//! Что делает: этап 5/6 — вход сторон момента из ленты (стакан биржи из записи эпизода или окна; цена DEX записанной
//! котировки — только для «приблизительно»), вид сторон без расчёта (по записи) и сеть момента.
//! Кто вызывает: replay/eval.rs.
//! От чего зависит: replay/moments.rs, replay/dex_side.rs, settings/evm_profiles.rs, core/types.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::OrderBook;

use super::moments::{Feed, Moment};

/// Сторона момента: стакан биржи (ссылка на стакан момента — без копии, 14.12.2026) или цена DEX (с текстом,
/// почему не точно).
pub enum Got<'a> {
    Book(&'a OrderBook),
    Dex(Decimal, String),
}

impl Got<'_> {
    /// Стакан, если сторона — биржа. Ошибок нет.
    pub fn as_book(&self) -> Option<&OrderBook> {
        match self {
            Got::Book(b) => Some(*b),
            Got::Dex(..) => None,
        }
    }
}

/// Что делает: вход стороны из ленты момента. Принимает: момент, сторону (true — продажа), DEX ли она.
/// Возвращает: Got. Ошибки: текст «чего нет».
pub fn side(m: &Moment, sell: bool, dex: bool) -> Result<Got<'_>, String> {
    let v = if sell { &m.dir.sell_on } else { &m.dir.buy_on };
    match (&m.feed, dex) {
        (Feed::Missing(why), _) => Err(why.clone()),
        (Feed::Ep { rec, pools, .. }, true) => {
            let price = if sell { rec.sell_avg } else { rec.buy_avg };
            Ok(Got::Dex(price, super::dex_side::exact_missing(pools)))
        }
        (Feed::Ep { books, .. }, false) => books
            .iter()
            .find(|b| &b.venue == v)
            .map(Got::Book)
            .ok_or_else(|| format!("стакана {} в записи эпизода нет", v.0)),
        (Feed::Point { price, dex: dv, .. }, true) if dv == &v.0 => {
            Ok(Got::Dex(*price, super::dex_side::exact_missing(&[])))
        }
        (Feed::Point { .. }, true) => Err(format!("точка окна не по площадке {}", v.0)),
        (Feed::Point { books, .. }, false) => match books.get(&v.0) {
            Some(Ok(b)) => Ok(Got::Book(b)),
            Some(Err(e)) => Err(format!("стакан окна {}: {e}", v.0)),
            None => Err(format!("стакана {} в окне нет", v.0)),
        },
    }
}

/// Вид сторон без расчёта: по записи (пулы эпизода / точка окна — DEX, стакан — биржа). Ошибок нет.
pub fn fallback_kinds(m: &Moment) -> Option<(bool, bool)> {
    let d = &m.dir;
    match &m.feed {
        Feed::Ep { pools, .. } => {
            let on = |v: &str| {
                pools
                    .iter()
                    .any(|p| p.get("venue").and_then(|x| x.as_str()) == Some(v))
            };
            Some((on(&d.buy_on.0), on(&d.sell_on.0)))
        }
        Feed::Point { dex, .. } => Some((dex == &d.buy_on.0, dex == &d.sell_on.0)),
        Feed::Missing(_) => None,
    }
}

/// Текст вида направления. Ошибок нет.
pub fn kind_text(k: Option<(bool, bool)>) -> String {
    match k {
        Some((false, true)) => "cex_dex",
        Some((true, false)) => "dex_cex",
        Some((false, false)) => "cex_cex",
        Some((true, true)) => "dex_dex",
        None => "?",
    }
    .into()
}

/// Сеть момента: сеть монеты; без неё в старой базе — сеть площадки DEX направления (settings/evm_profiles.rs), иначе
/// bsc (CLAUDE.md: старые записи без сети — BSC). Решение 532: в новой базе запись без сети — «?» (сети по умолчанию
/// нет, пропуск виден в отчёте). Принимает: момент, старая ли база. Ошибок нет.
pub fn net_of(m: &Moment, legacy: bool) -> String {
    let d = &m.dir;
    if let Some(c) = &d.asset.chain {
        return c.as_str().to_string();
    }
    if !legacy {
        return "?".into();
    }
    [&d.buy_on, &d.sell_on]
        .iter()
        .find_map(|v| crate::settings::evm_profiles::profile(&v.0))
        .map(|p| p.chain.to_string())
        .unwrap_or_else(|| "bsc".into())
}
