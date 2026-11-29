//! Файл: core/intermediate.rs
//! Что делает: промежуточные монеты (решение 52) — переключатель и список адресов сети площадки DEX по площадке DEX:
//! включено — монета допускается и с пулом только с промежуточной монетой (маршрут «USDT → промежуточная →
//! монета» в одной транзакции строит адаптер DEX); выключено — только пулы с USDT. Включено, а список
//! не задан или пуст — честное «не задано»: такая монета не допускается (не торгуем по USDT молча вместо).
//! Тикер промежуточной монеты — по сети площадки DEX и адресу контракта из справочника бирж (ticker_of_in; для живой
//! цены и подписи). Аудит Base/Ethereum: подпись экрана монет (coins_view.rs) — в сети площадки DEX.
//! Кто вызывает: core/rebuild.rs (справочник), core/subscribe.rs (стаканы бирж), core/coins_view.rs.
//! От чего зависит: settings, core/types.
//! Настройки: dex.intermediate_enabled, dex.intermediate_tokens (по площадке DEX).

use alloy_primitives::Address;
use serde::Serialize;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::store::Store;

/// Состояние настройки на площадке DEX.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Intermediate {
    /// Выключено (или не задано переключение — тогда тоже только USDT; причина в NotConfigured нет,
    /// т.к. выключено — значит маршрут только через USDT по решению 52).
    Off,
    /// Включено, список адресов.
    On(Vec<Address>),
    /// Не задано: переключатель или (при включённом) список — текст причины.
    NotConfigured(String),
}

/// Читает настройку площадки DEX. Принимает: хранилище, площадку. Возвращает: Intermediate.
/// Переключатель не задан — NotConfigured (значений по умолчанию нет).
pub fn read(s: &Store, venue: &VenueId) -> Intermediate {
    let at = At {
        venue: Some(&venue.0),
        coin: None,
    };
    match s.flag("dex.intermediate_enabled", at) {
        Err(e) => Intermediate::NotConfigured(e.message),
        Ok(false) => Intermediate::Off,
        Ok(true) => match s.addresses("dex.intermediate_tokens", at) {
            Ok(list) if !list.is_empty() => Intermediate::On(list),
            Ok(_) => Intermediate::NotConfigured(
                "dex.intermediate_enabled = да, а список dex.intermediate_tokens пуст — задайте адреса".into(),
            ),
            Err(e) => Intermediate::NotConfigured(e.message),
        },
    }
}

/// Что делает: тикер токена по сети и адресу (решение 431: запись справочника этой сети — Asset.chain; адрес в другой
/// сети — другая монета). Принимает: справочник, сеть (None — по умолчанию), адрес. Возвращает: тикер или None.
/// Ошибок нет.
pub fn ticker_of_in(
    networks: &super::registry_build::Networks,
    chain: Option<&crate::core::types::ChainId>,
    addr: Address,
) -> Option<String> {
    networks
        .values()
        .flat_map(|l| l.iter())
        .find(|i| i.asset.contract == Some(addr) && i.asset.chain.as_ref() == chain)
        .map(|i| i.asset.ticker.clone())
}

/// Подпись промежуточной монеты: тикер (если биржа знает адрес в сети площадки DEX) и адрес. Аудит Base/Ethereum:
/// сеть — площадки DEX (у Base — Some("base")), а не всегда сеть по умолчанию. Принимает: справочник, сеть площадки DEX
/// (канонический вид, None — сеть по умолчанию), адрес. Ошибок нет.
pub fn label(
    networks: &super::registry_build::Networks,
    chain: Option<&crate::core::types::ChainId>,
    addr: Address,
) -> String {
    match ticker_of_in(networks, chain, addr) {
        Some(t) => format!("{t} ({addr})"),
        None => addr.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use alloy_primitives::address;

    use super::label;
    use crate::core::types::{ChainId, CoinNetworkInfo, VenueId};

    /// Аудит Base/Ethereum: промежуточная монета Base (WETH 0x4200…0006 — из записанного tests/data/base_dex_read_2026-11-28.json)
    /// подписывается тикером записи справочника сети Base; поиск в сети по умолчанию её не находит (только адрес).
    #[test]
    fn label_uses_chain_of_dex_venue() {
        let weth = address!("0x4200000000000000000000000000000000000006");
        let row: CoinNetworkInfo = serde_json::from_value(serde_json::json!({
            "venue": "bingx",
            "asset": { "chain": "base", "ticker": "WETH", "bsc_contract": weth.to_string() },
            "network": "BASE",
            "deposit_enabled": true,
            "withdraw_enabled": true,
            "withdraw_fee": null,
            "withdraw_min": null,
            "withdraw_max": null,
            "deposit_min": null,
            "deposit_confirmations": null,
            "updated_at": "2026-11-28T00:00:00Z"
        }))
        .unwrap();
        let mut nets = HashMap::new();
        nets.insert(VenueId("bingx".into()), Arc::new(vec![row]));
        let base = ChainId("base".into());
        assert_eq!(label(&nets, Some(&base), weth), format!("WETH ({weth})"));
        assert_eq!(label(&nets, None, weth), weth.to_string());
    }
}
