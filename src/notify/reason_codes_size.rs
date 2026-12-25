//! Файл: notify/reason_codes_size.rs
//! Что делает: решение 662 — человеческая формулировка отказов ордера по размеру и по цене, у которых не было своего текста.
//! Смысл — из официальных таблиц ошибок бирж; число, до которого уменьшать, ни одна из них не даёт — объём выбирает человек:
//! - OKX https://www.okx.com/docs-v5/en/#error-code — 51005, 51203 (предел ордера), 51201, 51202 (предел рыночного ордера);
//! - Bybit https://bybit-exchange.github.io/docs/v5/error — 170124 «Order amount too large.»;
//! - HTX https://huobiapi.github.io/docs/spot/v1/en/#error-code — order-marketorder-amount-sell-max-error;
//! - Poloniex https://api-docs.poloniex.com/spot/error-code — 21349 (сумма велика), 21356 («too much price movement»);
//! - Phemex https://phemex-docs.github.io/#error-codes — 11053, 11055 (цена), 11056, 11114 (количество, сумма);
//! - XT https://doc.xt.com/docs/spot/Access%20Description/ResponseCode — ORDER_F0202 (количество), ORDER_F0601 (PROTECTION_MARKET).
//!
//! Кто вызывает: notify/reason_codes.rs (lookup — после reason_codes_range.rs, перед общим словарём).
//! От чего зависит: ничего.
//! Настройки: нет.

/// Человеческая формулировка кода. Принимает: id площадки, код (число или метка строкой). Возвращает: текст или None.
pub fn lookup(venue: &str, code: &str) -> Option<&'static str> {
    Some(match (venue, code) {
        ("okx", "51005" | "51203") => "сумма или количество ордера больше предела биржи",
        ("okx", "51201" | "51202") => "рыночный ордер больше предела биржи",
        ("bybit", "170124") => "ордер слишком большой для биржи",
        ("htx", "order-marketorder-amount-sell-max-error") => {
            "рыночная продажа больше предела биржи"
        }
        ("poloniex", "21349") => "сумма ордера слишком велика — нужен меньший объём",
        ("poloniex", "21356") => "ордер слишком сильно сдвинул бы цену — нужен меньший объём",
        ("phemex", "11053" | "11055") => "цена ордера вне пределов биржи",
        ("phemex", "11056" | "11114") => "количество или сумма ордера больше предела биржи",
        ("xt", "ORDER_F0202") => "количество больше предела пары",
        ("xt", "ORDER_F0601") => "рыночный ордер остановлен защитой цены биржи",
        _ => return None,
    })
}
