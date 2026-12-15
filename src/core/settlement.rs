//! Файл: core/settlement.rs.
//! Что делает: проверка валюты прямого возврата выручки (USDT). Модель лимитной конверсии денежного круга
//! (Conversion, conversion, point_conversion, fund_for, preview, sell_within) удалена вместе с кругом (решение 516,
//! шаг 4, часть 2).
//! Кто вызывает: core/usdt_return.rs, core/usdt_sources.rs.
//! От чего зависит: settings/evm_profiles.rs (LEDGER_QUOTE).
//! Настройки: нет.

/// Что делает: прямой возврат требует валюту отправителя USDT; явно объявленная другая валюта получателя — отказ
/// (конвертаций между валютами нет, решение 516). Принимает: валюту отправителя, валюту получателя (необязательно).
/// Ошибки: текст причины.
pub fn direct_return(sender: &str, recipient: Option<&str>) -> Result<(), String> {
    if sender != crate::settings::evm_profiles::LEDGER_QUOTE
        || recipient.is_some_and(|v| v != sender)
    {
        return Err(
            "Для различных расчётных валют нужны dex.settlement_contract и исполнимая конверсия"
                .into(),
        );
    }
    Ok(())
}
