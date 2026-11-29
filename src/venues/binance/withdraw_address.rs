//! Файл: venues/binance/withdraw_address.rs
//! Что делает: до покупки (предпроверка ядра core/precheck_deposit.rs → контракт check_withdraw_destination) проверяет,
//! что адрес получателя есть в белом списке адресов вывода Binance для этой монеты и сети. Аудит круга Base 29.11.2026:
//! при включённом в кабинете белом списке вывод на адрес вне списка получает −4035 «This address is not on the
//! whitelist» уже после покупки — деньги в монете, которую нельзя вывести. Работает одинаково для монеты (нога Return)
//! и для USDC (нога Fund): та же функция по монете и сети.
//! Белый список включается в кабинете, по API его состояние не читается — поэтому проверка идёт только при
//! venue.withdraw_address_book [binance] = да (Тигран ставит так, как включено в кабинете); не задана — как раньше.
//! Кто вызывает: mod.rs (needs_withdraw_destination_address, check_withdraw_destination).
//! От чего зависит: rest.rs (подписанный GET), num.rs, ctx.rs, errors.rs.
//! Настройки: venue.withdraw_address_book [binance].
//!
//! Официальная документация:
//! - «Fetch withdraw address list (USER_DATA)» GET /sapi/v1/capital/withdraw/address/list
//!   https://developers.binance.com/docs/wallet/capital/fetch-withdraw-address — массив записей: address, addressTag,
//!   coin, name, network, origin, originType, whiteStatus («Is it whitelisted»). То же — в docs/notes/binance-analysis
//!   (официальный SDK).
//! - «Error Code» https://developers.binance.com/docs/wallet/error-code — −4035 CAPITAL_WITHDRAW_NOT_WHITE_ADDRESS «This
//!   address is not on the whitelist», −4036 CAPITAL_WITHDRAW_NEW_ADDRESS «The new address needs to be withdrawn in {0}
//!   hours» (errors.rs → InvalidAddress).
//!
//! Адрес сравнивается без учёта регистра (EVM-адрес один в любом регистре), сеть и монета — точно (тикер и network —
//! те же значения, что в POST /sapi/v1/capital/withdraw/apply). Запись с addressTag не подходит: вывод уходит без тега.

use reqwest::Method;
use serde_json::Value;

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

const PATH: &str = "/sapi/v1/capital/withdraw/address/list";
/// Настройка: в кабинете Binance включён белый список адресов вывода.
pub const SETTING: &str = "venue.withdraw_address_book";

/// Что делает: нужна ли проверка (настройка). Принимает: окружение. Возвращает: true — задано «да». Ошибок нет
/// (не задана или не читается — false, как раньше).
pub fn enabled(ctx: &Ctx) -> bool {
    ctx.flag(SETTING).unwrap_or(false)
}

/// Что делает: проверка назначения вывода (шапка). Принимает: окружение, тикер Binance, сеть Binance (network), адрес.
/// Возвращает: Ok — запись в белом списке есть. Ошибки: WithdrawRejected — подходящей записи нет (в тексте — что есть
/// для этого адреса); BadResponse — ответ не массив; коды Binance, связь.
pub async fn check(ctx: &Ctx, coin: &str, network: &str, address: &str) -> GatewayResult<()> {
    let data = rest::signed(ctx, Method::GET, PATH, vec![], Op::Other).await?;
    let rows = data
        .as_array()
        .ok_or_else(|| super::errors::bad("withdraw/address/list не массив", &data.to_string()))?;
    match verdict(rows, coin, network, address) {
        Ok(()) => Ok(()),
        Err(other) => {
            let seen = if other.is_empty() {
                "записей с этим адресом нет".to_string()
            } else {
                format!("записи с этим адресом: {}", other.join(", "))
            };
            Err(ctx.tag(GatewayError::new(
                ErrorCode::WithdrawRejected,
                None,
                format!(
                    "в белом списке адресов вывода Binance нет {coin} в сети {network} на {address} ({seen}) — \
                     добавьте адрес в кабинете (venue.withdraw_address_book = да: белый список включён)"
                ),
            )))
        }
    }
}

/// Что делает: чистый разбор списка (без сети, для тестов). Принимает: записи, тикер, сеть, адрес.
/// Возвращает: Ok — есть запись с тем же адресом, монетой, сетью, без тега и whiteStatus = true; Err(список
/// «монета/сеть (whiteStatus …)» записей того же адреса, не подошедших). Ошибок нет.
pub fn verdict(
    rows: &[Value],
    coin: &str,
    network: &str,
    address: &str,
) -> Result<(), Vec<String>> {
    let mut other = vec![];
    for r in rows {
        if !num::text_opt(r, "address").is_some_and(|a| a.eq_ignore_ascii_case(address)) {
            continue;
        }
        let c = num::text_opt(r, "coin").unwrap_or_default();
        let n = num::text_opt(r, "network").unwrap_or_default();
        let white = r.get("whiteStatus").and_then(Value::as_bool) == Some(true);
        let no_tag = num::text_opt(r, "addressTag").is_none();
        if c == coin && n == network && white && no_tag {
            return Ok(());
        }
        other.push(format!("{c}/{n} (whiteStatus {white})"));
    }
    Err(other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Строки — в форме примера документации «Fetch withdraw address list» (адрес обезличен).
    #[test]
    fn address_must_be_whitelisted_for_coin_and_network() {
        let a = "0xA9c3000000000000000000000000000000002817";
        let row = |coin: &str, net: &str, white: bool| json!({"address":a,"addressTag":"","coin":coin,"name":"w5","network":net,"origin":"bla","originType":"others","whiteStatus":white});
        assert_eq!(
            verdict(
                &[row("USDC", "BASE", true)],
                "USDC",
                "BASE",
                &a.to_lowercase()
            ),
            Ok(())
        );
        assert_eq!(
            verdict(&[row("MOEW", "BASE", true)], "MOEW", "BASE", a),
            Ok(())
        );
        assert_eq!(
            verdict(&[row("USDC", "BSC", true)], "USDC", "BASE", a),
            Err(vec!["USDC/BSC (whiteStatus true)".into()])
        );
        assert!(verdict(&[row("USDC", "BASE", false)], "USDC", "BASE", a).is_err());
        let mut tagged = row("USDC", "BASE", true);
        tagged["addressTag"] = json!("7");
        assert!(verdict(&[tagged], "USDC", "BASE", a).is_err());
        assert_eq!(verdict(&[], "USDC", "BASE", a), Err(vec![]));
    }
}
