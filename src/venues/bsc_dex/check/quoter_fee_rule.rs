//! Файл: venues/bsc_dex/check/quoter_fee_rule.rs
//! Что делает: решение 560 — чистые правила итога доказательства комиссии пары по роутеру (check/quoter_fee.rs).
//! Вынесены, чтобы единственное место, где ошибка дала бы «прошла» без доказательства, проверялось тестом.
//! verdict: исход шагов → итог стороны. Пул не подошёл — первая пауза как есть, без приписки. Не доказано (суммы,
//! пакет, пара, сдвиг настроек) — первая пауза с припиской «комиссия пары по роутеру не доказана: …». Доказано — по
//! исходу записи в книгу и реестр (pools/v2_router_fee_reg.rs Set): записано, уже такая, в книге не старше с тем же
//! значением — «прошла» на блоке сверки; в книге другая комиссия с блока не старше, пул снят, запись не простая пара
//! V2 — пауза с припиской.
//! В приписках меняются только десятичные числа: ключ причины (pools/progress.rs reason_key) цифры убирает, приписки
//! с разными числами — одна причина. Текст узла в приписку не идёт (он — одной строкой журнала, quoter_fee.rs).
//! Кто вызывает: check/quoter_fee.rs; тесты (tests/v2_fee_router_560/rule.rs).
//! От чего зависит: check/quoter_compare.rs (Cmp), check/reprobe_rule.rs (note), pools/v2_router_fee.rs (Found),
//! pools/v2_router_fee_reg.rs (Set).
//! Настройки: нет.

use super::super::pools::v2_router_fee::Found;
use super::super::pools::v2_router_fee_reg::Set;
use super::quoter_compare::Cmp;
use super::reprobe_rule::note;

/// Начало приписки к причине паузы.
pub const UNPROVEN: &str = "комиссия пары по роутеру не доказана";
/// Приписка: поколение настроек сдвинулось за время доказательства. Поколение одно на всё хранилище: растёт от любой
/// правки любой настройки и от отметок ядра (settings/store_mark.rs) — редкая ложная пауза на один круг сверки.
pub const MOVED: &str = "настройки сменились во время доказательства — повторит следующая сверка";
/// Приписка: пул снят из реестра, пока шло доказательство.
pub const GONE: &str = "пул снят из реестра во время доказательства";
/// Приписка: запись пула за время доказательства перестала быть простой парой V2.
pub const UNFIT: &str = "запись пула больше не простая пара V2";

/// Исход шагов доказательства (check/quoter_fee.rs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Пул не подходит для доказательства (pools/v2_router_fee.rs allowed).
    NotAllowed,
    /// Не доказано — слова причины.
    Unproven(String),
    /// Комиссия доказана (доли 1e-6); исход её записи в книгу и реестр.
    Stored { pips: u32, set: Set },
}

/// Приписка: в книге уже другая комиссия с блока не старше блока доказательства. Принимает: запись книги, блок
/// доказательства. Ошибок нет.
pub fn newer(f: Found, block: u64) -> String {
    if f.block > block {
        format!("в книге комиссия с более нового блока: {} из 1e6", f.pips)
    } else {
        format!("в книге другая комиссия с того же блока: {} из 1e6", f.pips)
    }
}

/// Итог стороны по исходу шагов (см. шапку; чистая, тестируется перебором исходов). Принимает: первую паузу сверки,
/// исход шагов. Возвращает: первую паузу как есть, её же с припиской или «прошла» на блоке первой паузы; не пауза на
/// входе — как есть. Ошибок нет.
pub fn verdict(first: Cmp, step: Step) -> Cmp {
    let block = match &first {
        Cmp::Pause { block, .. } => *block,
        _ => return first,
    };
    let why = match step {
        Step::NotAllowed => return first,
        Step::Unproven(why) => why,
        Step::Stored { pips, set } => match set {
            Set::Written { .. } | Set::Same => return Cmp::Ok { block },
            Set::Newer(f) if f.pips == pips => return Cmp::Ok { block },
            Set::Newer(f) => newer(f, block),
            Set::Gone => GONE.to_string(),
            Set::Unfit => UNFIT.to_string(),
        },
    };
    note(first, &format!("{UNPROVEN}: {why}"))
}
