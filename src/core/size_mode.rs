//! Файл: core/size_mode.rs
//! Что делает: режим доказанного потолка прибыли (решение 602, t159 рев.1) — читает size.bound_mode и её параметры:
//! - record — только запись: после ответа, фоном, проверка верха и счётчики (решения и точки прежние);
//! - search — ещё усиленный отсев (sieve_more.rs, только при sieve.audit_share > 0), добор (size_topup.rs) и верх цикла.
//!
//! Не задана или неверна — режима нет, ни одна новая ветка не выполняется.
//! Кто вызывает: core/sieve_more.rs, size_topup.rs, cycle_topup.rs.
//! От чего зависит: settings.
//! Действует ли search для пары «тип направления · вид пула», решает запись (size_bound_rec.rs lack), не владелец.
//! Настройки: size.bound_mode, size.bound_gap_usd, size.bound_extra_evals, size.bound_min_tight (вся система),
//! sieve.audit_share (только наличие).

use rust_decimal::Decimal;

use crate::settings::read::At;
use crate::settings::store::Store;

/// Имя настройки режима.
pub const MODE: &str = "size.bound_mode";
/// Допустимый недобор g, валюта сети.
pub const GAP: &str = "size.bound_gap_usd";
/// Предел добавочных расчётов N.
pub const EXTRA: &str = "size.bound_extra_evals";
/// Сколько тесных сверок на пару «тип направления · вид пула» нужно, чтобы search действовал.
pub const NEED: &str = "size.bound_min_tight";

/// Режим.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Record,
    Search,
}

/// Режим и параметры добора (одно чтение на кандидата). None в gap / extra — не заданы: добора нет.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub mode: Mode,
    pub gap: Option<Decimal>,
    pub extra: Option<u32>,
    pub need: Option<u32>,
}

impl Rule {
    /// Имена незаданных настроек, без которых ни добора, ни сверки нет. Ошибок нет.
    pub fn missing(&self) -> String {
        let all = [(self.gap.is_none(), GAP), (self.extra.is_none(), EXTRA)];
        let names: Vec<&str> = all.iter().filter(|x| x.0).map(|x| x.1).collect();
        names.join(", ")
    }

    /// Параметры добора: (g, N); None — не заданы. Ошибок нет.
    pub fn topup(&self) -> Option<(Decimal, u32)> {
        self.gap.zip(self.extra)
    }
}

/// Что делает: режим. Принимает: настройки. Возвращает: None — не задан. Ошибок нет.
pub fn mode(s: &Store) -> Option<Mode> {
    match s.text(MODE, At::default()).ok()?.as_str() {
        "record" => Some(Mode::Record),
        "search" => Some(Mode::Search),
        _ => None,
    }
}

/// Что делает: режим с параметрами. Принимает: настройки. Возвращает: None — режим не задан. Ошибок нет.
pub fn rule(s: &Store) -> Option<Rule> {
    let at = At::default();
    Some(Rule {
        mode: mode(s)?,
        gap: s.decimal(GAP, at).ok().filter(|g| *g > Decimal::ZERO),
        extra: count(s, EXTRA),
        need: count(s, NEED),
    })
}

/// Целое > 0; None — не задана или неверна. Ошибок нет.
fn count(s: &Store, name: &str) -> Option<u32> {
    let n = s.integer(name, At::default()).ok()?;
    u32::try_from(n).ok().filter(|n| *n > 0)
}

/// Что делает: действует ли усиленный отсев (Р5 критики): режим search и живой контроль sieve.audit_share > 0 — ошибка
/// кода здесь отнимает сделку. Принимает: настройки. Ошибок нет.
pub fn sieve_on(s: &Store) -> bool {
    mode(s) == Some(Mode::Search)
        && s.decimal("sieve.audit_share", At::default())
            .is_ok_and(|x| x > Decimal::ZERO)
}
