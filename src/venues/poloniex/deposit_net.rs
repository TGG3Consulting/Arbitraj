//! Файл: venues/poloniex/deposit_net.rs
//! Что делает: сеть ядра (blockchain справочника) для записи депозита Poloniex. В записи Wallets Activity поля сети нет,
//! есть currency — имя монеты в сети (у вывода BNB по BSC это «BSC», tests/data/poloniex_withdraw_alias_2026-11-23).
//! Раньше сеть депозита была "" — сверка зачисления ядра (core/settlement_transfer.rs verified) рвалась после того, как
//! деньги уже ушли (аудит круга Base 29.11.2026, Д3а). Теперь: currency записи → единственная сеть монеты с таким
//! networkList.coin → её blockchain; не единственная или нет — сеть "" и запись в журнал (не угадываем).
//! Кто вызывает: deposits.rs.
//! От чего зависит: wallet.rs (one_raw — справочник одной монеты), networks_parse.rs (coins), num.rs, ctx.rs.
//! Настройки: нет.
//!
//! Официально: Currency Information V2 https://api-docs.poloniex.com/spot/api/public/reference-data —
//! networkList[].coin «Currency symbol», blockchain «Network the currency runs on»; Wallets Activity Records
//! https://api-docs.poloniex.com/spot/api/private/wallet#wallets-activity-records — currency.

use serde_json::Value;

use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::{networks_parse, num, wallet};

/// Что делает: сеть депозита. Принимает: окружение, тикер монеты запроса, currency записи.
/// Возвращает: Some(blockchain) — единственная сеть с этим именем монеты; None — нет или неоднозначно.
/// Ошибки: справочник (связь, формат) — сбой остаётся сбоем.
pub async fn of(ctx: &Ctx, ticker: &str, currency: &str) -> GatewayResult<Option<String>> {
    let data = wallet::one_raw(ctx, ticker).await?;
    Ok(pick(&data, currency))
}

/// Что делает: чистый выбор сети по ответу справочника (для тестов). Принимает: ответ /v2/currencies/{currency},
/// currency записи. Возвращает: blockchain единственной сети с networkList.coin = currency (без учёта регистра) или None.
pub fn pick(data: &Value, currency: &str) -> Option<String> {
    let mut found = networks_parse::coins(data)
        .into_iter()
        .filter_map(|c| c.get("networkList").and_then(Value::as_array))
        .flatten()
        .filter(|n| num::text_opt(n, "coin").is_some_and(|c| c.eq_ignore_ascii_case(currency)))
        .filter_map(|n| num::text_opt(n, "blockchain"));
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

#[cfg(test)]
mod tests {
    use super::pick;
    use serde_json::json;

    /// Форма — живой ответ USDC 29.11.2026 (tests/data/base_settlement_public_sources.json: coin USDCBASE, blockchain
    /// ETHBASE) и соседняя сеть с именем монеты USDC.
    #[test]
    fn network_coin_name_maps_to_blockchain() {
        let data = json!({"coin":"USDC","networkList":[
            {"coin":"USDCBASE","blockchain":"ETHBASE","contractAddress":"0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"},
            {"coin":"USDC","blockchain":"ETH"}
        ]});
        assert_eq!(pick(&data, "USDCBASE").as_deref(), Some("ETHBASE"));
        assert_eq!(pick(&data, "usdc").as_deref(), Some("ETH"));
        assert_eq!(pick(&data, "USDCTRON"), None);
        let twice = json!({"coin":"X","networkList":[{"coin":"X","blockchain":"A"},{"coin":"X","blockchain":"B"}]});
        assert_eq!(pick(&twice, "X"), None);
    }
}
