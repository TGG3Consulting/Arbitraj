//! Файл: core/settlement_market.rs.
//! Что делает: валюта площадки (ticker — venue.quote_asset), расчётный ERC-20 DEX (configured) и рынок «DEX ↔ биржа»
//! с отдельной монетой расчёта (Market::new — признак брони cash_order.rs). Денежный круг (mixed, Market::direction и
//! методы шагов круга) удалён (решение 516, шаг 4, часть 2).
//! Кто вызывает: cash_order.rs, cash_same.rs, credit_expect.rs, subscribe*.rs, settlement_pool.rs, usdt_return.rs и др.
//! От чего зависит: реестр площадок, подтверждённые записи сетей биржи и настройки DEX.
//! Настройки: dex.chain, dex.settlement_contract, venue.quote_asset, сетевые имена площадок.
use super::{
    engine::Core,
    types::{Asset, ChainId, VenueId},
};
use crate::settings::{evm_profiles, read::At};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Market {
    pub dex: VenueId,
    pub chain: ChainId,
    pub evm_chain_id: u64,
    pub cex_network: String,
    pub cex: VenueId,
    pub asset: Asset,
    /// Отсутствие означает совпавшие символы. Старые ключи с такими символами сохраняют исходный JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cex_asset_symbol: Option<String>,
    pub quote: String,
}

pub fn ticker(core: &Core, v: &VenueId) -> Result<String, String> {
    core.inner
        .deps
        .settings
        .text(
            "venue.quote_asset",
            At {
                venue: Some(&v.0),
                coin: None,
            },
        )
        .map_err(|e| e.message)
}
pub fn configured(core: &Core, dex: &VenueId) -> Result<Option<Asset>, String> {
    let s = &core.inner.deps.settings;
    if !evm_profiles::uses_settlement_contract(s, &dex.0) {
        // Решение 530: расчётная монета DEX ≠ валюте её сети — нужен закреплённый токен (как раньше с USDT).
        if let (Ok(t), Ok(n)) = (ticker(core, dex), super::net_cash::of_venue(core, dex))
            && t != n
        {
            return Err(format!(
                "{}: для расчётной валюты требуется dex.settlement_contract",
                dex.0
            ));
        }
        return Ok(None);
    }
    let chain = super::chain::chain_at(s, dex)?;
    let ticker = ticker(core, dex)?;
    let contract = evm_profiles::settlement_contract(s, &dex.0, chain.as_str(), &ticker)?;
    let Some(contract) = contract else {
        return Ok(None);
    };
    let tag = super::chain::tag_of_dex(core, dex)?;
    Ok(Some(Asset {
        chain: tag,
        ticker,
        contract: Some(contract),
    }))
}
impl Market {
    pub fn new(core: &Core, dex: &VenueId, cex: &VenueId) -> Result<Self, String> {
        if !super::daily_venue::is_dex(core, &dex.0) || super::daily_venue::is_dex(core, &cex.0) {
            return Err("Требуются площадка DEX и исходная биржа".into());
        }
        let chain = super::chain::chain_at(&core.inner.deps.settings, dex)?;
        let at = At {
            venue: Some(&dex.0),
            coin: None,
        };
        let evm_chain_id = core
            .inner
            .deps
            .settings
            .integer("dex.evm_chain_id", at)
            .map_err(|e| e.message)?;
        let asset = configured(core, dex)?.ok_or("Не задан контракт расчётного токена DEX")?;
        let cex_network = crate::gateway::own_nets::name_of(
            &core.inner.deps.settings,
            At {
                venue: Some(&cex.0),
                coin: None,
            },
            asset.chain.as_ref(),
        )
        .map_err(|e| e.message)?;
        let rows = super::engine::rd(&core.inner.networks);
        let row = super::settlement_network::erc20(
            core,
            rows.get(cex)
                .map(|rows| rows.as_slice())
                .unwrap_or_default(),
            cex,
            &cex_network,
            &asset,
        )?;
        let cex_asset_symbol = cash_alias(&asset, &row.asset);
        drop(rows);
        let quote = ticker(core, cex)?;
        if quote == cex_asset_symbol.as_deref().unwrap_or(&asset.ticker) {
            return Err(
                "Расчётные валюты сторон совпадают, отдельная конверсия не требуется".into(),
            );
        }
        Ok(Self {
            dex: dex.clone(),
            chain,
            evm_chain_id,
            cex_network,
            cex: cex.clone(),
            asset,
            cex_asset_symbol,
            quote,
        })
    }
    pub fn cex_symbol(&self) -> &str {
        self.cex_asset_symbol
            .as_deref()
            .unwrap_or(&self.asset.ticker)
    }
}

fn cash_alias(dex: &Asset, cex: &Asset) -> Option<String> {
    (cex.ticker != dex.ticker).then(|| cex.ticker.clone())
}
#[cfg(test)]
#[path = "settlement_alias_tests.rs"]
mod tests;
