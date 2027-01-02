//! Файл: core/manual_own/sold_check.rs (до решения 587 — core/manual_sold_check.rs)
//! Что делает: решение 236, дополнение п. 3 (техлид 09.11 по поручению Тиграна) — проверка ввода «Продано вручную»:
//! введённая выручка человека больше стоимости остатка сделки по рынку больше чем на manual.sold_max_over_pct % —
//! отказ с причиной и просьбой проверить (живой случай 20261108142947740PIT: за остаток 729 PIT, стоивший ~0, введено
//! 44.88 — выручка всей сделки). Стоимость по рынку — текущая котировка продажи остатка там, где он лежит, кошельком
//! сделки (trade_ops::deal_value — та же котировка, что у «Продать сейчас»): количество × средняя цена котировки (до
//! затрат продажи — человек вводит полученное, его затраты могли быть любыми, верхняя граница честная).
//! Настройка не задана — проверки нет (как раньше). Нет котировки (нет стакана, глубины, кошелька) — проверки нет,
//! пометка в ответе и хронологии. Остатка нет (qty = 0) — проверять нечего.
//! Решение 587: ответ различает «прошла» (passed) и «проверить нечем» — от этого зависит, едет ли ввод сам (human_sale.rs).
//! Кто вызывает: core/manual_halted.rs (sold_manually).
//! От чего зависит: trade_ops.rs (deal_value), deal.rs, settings.
//! Настройки: manual.sold_max_over_pct (необязательная).

use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::settings::read::At;

/// Итог проверки ввода.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Checked {
    /// Строка для ответа и хронологии (None — настройка не задана или остатка нет).
    pub text: Option<String>,
    /// Проверка выполнена и прошла: ввод в пределах стоимости остатка по рынку.
    pub passed: bool,
}

/// Что делает: проверка ввода. Принимает: ядро, сделку (снимок до закрытия), введённую выручку человека и её валюту (None — у сделки она одна).
/// Возвращает: passed — проверено и прошло; text — строка для ответа и хронологии (проверено или котировки нет); пусто —
/// проверки нет (настройка не задана, остатка нет). Ошибки: текст отказа — ввод больше стоимости по рынку больше чем на N %.
pub async fn check(core: &Core, deal: &Deal, (got, cur): (Decimal, Option<&str>)) -> Result<Checked, String> {
    let Ok(pct) = core
        .inner
        .deps
        .settings
        .decimal("manual.sold_max_over_pct", At::default())
    else {
        return Ok(Checked::default());
    };
    if deal.qty <= Decimal::ZERO {
        return Ok(Checked::default());
    }
    let (ticker, qty, at) = (&deal.direction.asset.ticker, deal.qty, &deal.at.0);
    // Аудит Base/Ethereum: ввод и котировка — в монете площадки, где монеты (quote_unit.rs).
    let unit = cur.map_or_else(|| crate::core::quote_unit::of(core, &deal.at), str::to_string);
    // Решение 770: котировка — в валюте сети, ввод — в своей: стоимость остатка — в валюте ввода, по K сделки.
    let rate = crate::core::deal_cash::value_in(deal, &deal.at, cur, Decimal::ONE).map_err(|no| no.to_string());
    let value = match (crate::core::trade_ops::deal_value(core, deal).await, rate) {
        (Ok((_, q)), Ok(rate)) => (qty * q.avg_price).checked_div(rate).unwrap_or_default(),
        (Err(e), _) | (_, Err(e)) => {
            let text = format!(
                "проверка ввода (manual.sold_max_over_pct) не выполнена — нет котировки продажи {qty} {ticker} на {at}: {e}"
            );
            return Ok(Checked { text: Some(text), passed: false });
        }
    };
    let max = value * (Decimal::ONE + pct / Decimal::ONE_HUNDRED);
    if got > max {
        return Err(format!(
            "введено {got} {unit} за {qty} {ticker}, а по рынку остаток стоит {} {unit} (котировка продажи на {at}) — больше чем на {pct} % (manual.sold_max_over_pct). Проверьте сумму: только ваша выручка за эти монеты, без выручки бота. Если сумма верна (цена выросла), повторите позже или временно очистите manual.sold_max_over_pct",
            value.round_dp(4)
        ));
    }
    let text = format!(
        "проверка ввода: остаток по рынку {} {unit}, ввод {got} {unit} — в пределах {pct} %",
        value.round_dp(4)
    );
    Ok(Checked { text: Some(text), passed: true })
}
