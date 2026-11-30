//! Файл: core/settlement_convert_check.rs.
//! Что делает: проверка ввода «Сконвертировано вручную» (решение арбитра 30.11.2026, вопрос 7) — тем же пределом, что у
//! «Продано вручную» (manual_sold_check.rs): введённые USDT больше стоимости остатка USDC по стакану USDC/USDT биржи
//! круга больше чем на manual.sold_max_over_pct % — отказ с причиной. Стоимость — котировка продажи остатка тем же
//! расчётом, что у конверсии круга (settlement::sell_within), ДО комиссии (человек вводит полученное, его комиссия
//! могла быть любой — верхняя граница честная). Настройка не задана — проверки нет; котировки нет (стакан, глубина) —
//! проверки нет, пометка в ответе и хронологии. Новой настройки нет.
//! Кто вызывает: core/settlement_convert_manual.rs (converted).
//! От чего зависит: settlement.rs (sell_within), settlement_market.rs, settings.
//! Настройки: manual.sold_max_over_pct (существующая, необязательная; только чтение).

use rust_decimal::Decimal;

use crate::settings::read::At;

use super::engine::Core;
use super::settlement_market::Market;

/// Что делает: проверка ввода. Принимает: ядро, рынок круга, остаток USDC, введённые USDT. Возвращает: Ok(None) —
/// проверки нет (настройка не задана); Ok(Some(строка)) — проверено или котировки нет (строка — для ответа и хронологии).
/// Ошибки: текст отказа — ввод больше стоимости по стакану больше чем на N %.
pub async fn check(
    core: &Core,
    m: &Market,
    usdc: Decimal,
    got: Decimal,
) -> Result<Option<String>, String> {
    let Ok(pct) = core
        .inner
        .deps
        .settings
        .decimal("manual.sold_max_over_pct", At::default())
    else {
        return Ok(None);
    };
    let (s, q) = (m.cex_symbol(), &m.quote);
    let value = match super::settlement::sell_within(core, m, usdc).await {
        Ok(c) => c.net_quote + c.fee_quote,
        Err(e) => {
            return Ok(Some(format!(
                "проверка ввода (manual.sold_max_over_pct) не выполнена — нет котировки продажи {usdc} {s} на {}: {e}",
                m.cex.0
            )));
        }
    };
    Ok(Some(within(value, pct, got, (usdc, s, q))?))
}

/// Что делает: сравнение ввода с пределом. Принимает: стоимость остатка, предел %, ввод, (остаток, символы).
/// Возвращает: строку «в пределах». Ошибки: текст отказа. Без запросов — для тестов.
pub(super) fn within(
    value: Decimal,
    pct: Decimal,
    got: Decimal,
    (usdc, s, q): (Decimal, &str, &str),
) -> Result<String, String> {
    let max = value * (Decimal::ONE + pct / Decimal::ONE_HUNDRED);
    if got > max {
        return Err(format!(
            "введено {got} {q} за {usdc} {s}, а по стакану остаток стоит {} {q} — больше чем на {pct} % (manual.sold_max_over_pct). Проверьте сумму; если она верна (курс вырос), повторите позже или временно очистите manual.sold_max_over_pct",
            value.round_dp(4)
        ));
    }
    Ok(format!(
        "проверка ввода: остаток по стакану {} {q}, ввод {got} {q} — в пределах {pct} %",
        value.round_dp(4)
    ))
}
