//! Файл: core/gas_buy/stage.rs
//! Что делает: этапы «Купить газ» (решение 497), их слова и смысл записи после перезапуска (решение 611): процесс упал
//! посреди покупки или вывода — исход неизвестен, решает человек («Проверено, снять»). Вынесено из gas_buy.rs.
//! Кто вызывает: core/gas_buy.rs, core/gas_buy_store.rs (load), api/gas_buy.rs, notify/press_gas.rs.
//! От чего зависит: rust_decimal, serde.
//! Настройки: нет.

use rust_decimal::Decimal;

/// Этап покупки.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Stage {
    Checking,
    Buying,
    /// Куплено (количество к выводу).
    Bought(Decimal),
    Withdrawing,
    /// Выведено и зачислено: хеш вывода.
    Credited(String),
    /// Куплено, вывод отклонён: количество на бирже (для «Повторить вывод»).
    WithdrawFailed(Decimal),
    /// Аудит С1: исход ордера покупки неизвестен.
    BuyUnknown,
    /// Аудит С2: исход вывода неизвестен (количество) — ждём поступление.
    WithdrawUnknown(Decimal),
}

/// Этап словами. Ошибок нет.
pub fn stage_text(s: &Stage) -> String {
    match s {
        Stage::Checking => "проверка".into(),
        Stage::Buying => "покупка".into(),
        Stage::Bought(q) => format!("куплено {q}"),
        Stage::Withdrawing => "вывод".into(),
        Stage::Credited(h) => format!("зачислено (вывод {h})"),
        Stage::WithdrawFailed(q) => format!("куплено {q}, вывод отклонён"),
        Stage::BuyUnknown => "исход покупки неизвестен".into(),
        // Запись прежней сборки: этап «вывод» был без количества.
        Stage::WithdrawUnknown(q) if q.is_zero() => "исход вывода неизвестен — ждём поступление".into(),
        Stage::WithdrawUnknown(q) => {
            format!("куплено {q}, исход вывода неизвестен — ждём поступление")
        }
    }
}

/// Этап с неизвестным исходом (С1, С2). Ошибок нет.
pub fn unknown(s: &Stage) -> bool {
    matches!(s, Stage::BuyUnknown | Stage::WithdrawUnknown(_))
}

/// Этап записи при запуске: команды уже нет. «Покупка» и «вывод» (их писала прежняя сборка) — исход неизвестен; куплено, а
/// вывод не начинался — «Повторить вывод». Ошибок нет.
pub fn after_restart(s: Stage) -> Stage {
    match s {
        Stage::Buying => Stage::BuyUnknown,
        Stage::Withdrawing => Stage::WithdrawUnknown(Decimal::ZERO),
        Stage::Bought(q) => Stage::WithdrawFailed(q),
        x => x,
    }
}
