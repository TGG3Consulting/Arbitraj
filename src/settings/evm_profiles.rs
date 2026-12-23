//! Идентичность дополнительных площадок Base, Ethereum и Arbitrum One. Настройки оператор вводит в UI.
//! Сверяется при загрузке и записи настроек. Схема API отдаёт те же данные редактору.
//! Источники: https://docs.base.org/get-started/connect-to-base, https://eips.ethereum.org/EIPS/eip-155 и
//! https://docs.arbitrum.io/build-decentralized-apps/reference/node-providers (Arbitrum One, chain ID 42161; запись
//! своего узла tests/data/arbitrum_node_2026-11-19/01_eth_chainId.json — 0xa4b1).

use serde::Serialize;
use serde_json::Value;

use super::{scope::Scope, store::Store};

/// Канонические идентификаторы. Наличие записи в справочнике не регистрирует площадку.
#[derive(Serialize)]
pub struct ChainMeta {
    pub venue: &'static str,
    pub chain: &'static str,
    pub evm_chain_id: u64,
    pub gas_mode: &'static str,
    pub public_channel: &'static str,
    /// Аудит settle-node п. 15: predeploy GasPriceOracle сети OP Stack (L1-плата, node/op_fees.rs) — у Base
    /// 0x420000000000000000000000000000000000000F (https://docs.optimism.io/op-stack/protocol/smart-contracts —
    /// L2 predeploys, GasPriceOracle); у сети без L1-платы — None.
    pub op_gas_price_oracle: Option<alloy_primitives::Address>,
}

pub const ETHEREUM_MAINNET: u64 = 1;
/// Base mainnet (https://docs.base.org/get-started/connect-to-base). Протоколы, развёрнутые только в Base (Hanji,
/// записанные снимки Raindex), сверяют сеть площадки (dex.evm_chain_id) с этим номером.
pub const BASE_MAINNET: u64 = 8453;
/// Arbitrum One. Профиль arb_dex (решение 585): узел и каналы — только свои, как у Base и Ethereum; канал сети —
/// секвенсор (send/sequencer.rs), общий открытый канал и каналы билдеров BSC площадке не принадлежат.
pub const ARBITRUM_ONE: u64 = 42161;

pub const PROFILES: &[ChainMeta] = &[
    ChainMeta {
        venue: "base_dex",
        chain: "base",
        evm_chain_id: BASE_MAINNET,
        gas_mode: "op_stack_eip1559",
        public_channel: "base_public",
        op_gas_price_oracle: Some(alloy_primitives::address!(
            "420000000000000000000000000000000000000f"
        )),
    },
    ChainMeta {
        venue: "eth_dex",
        chain: "ethereum",
        evm_chain_id: ETHEREUM_MAINNET,
        gas_mode: "ethereum_eip1559",
        public_channel: "ethereum_public",
        op_gas_price_oracle: None,
    },
    ChainMeta {
        venue: "arb_dex",
        chain: "arbitrum",
        evm_chain_id: ARBITRUM_ONE,
        gas_mode: "eip1559_l1",
        public_channel: "sequencer",
        op_gas_price_oracle: None,
    },
];

/// Ожидаемая идентичность для известной площадки.
pub fn profile(venue: &str) -> Option<&'static ChainMeta> {
    PROFILES.iter().find(|p| p.venue == venue)
}

/// Проверенная идентичность физической сети сохраняется при другом имени площадки.
pub fn by_chain_id(id: u64) -> Option<&'static ChainMeta> {
    PROFILES.iter().find(|p| p.evm_chain_id == id)
}

/// Модели подтверждённых сетей прежнего адаптера. Источники записанных RPC — tests/data/base_ethereum_networks.json,
/// tests/arbitrum_sub_dex_live.rs и tests/data/native_2026-10-25. Области настроек этих площадок исторически свободны.
pub fn legacy_network_mode(id: u64) -> Option<&'static str> {
    match id {
        56 => Some("legacy"),
        ARBITRUM_ONE => Some("eip1559_l1"),
        _ => None,
    }
}
/// Строгие модели требуют отдельного адреса узла, независимо от имени площадки.
pub fn isolated_transport(s: &Store, venue: &str) -> bool {
    if profile(venue).is_some() {
        return true;
    }
    let scope = Scope::Venue(venue.into());
    s.get_exact("dex.evm_chain_id", &scope)
        .and_then(|v| v.as_u64())
        .and_then(by_chain_id)
        .is_some()
        || s.get_exact("dex.gas_mode", &scope)
            .is_some_and(|v| matches!(v.as_str(), Some("op_stack_eip1559" | "ethereum_eip1559")))
}

/// Идентичность площадки по её сохранённой физической сети либо по защищённому имени профиля.
pub fn configured(s: &Store, venue: &str) -> Option<&'static ChainMeta> {
    profile(venue).or_else(|| {
        s.get_exact("dex.evm_chain_id", &Scope::Venue(venue.into()))
            .and_then(|n| n.as_u64())
            .and_then(by_chain_id)
    })
}

/// Настройки конкретной сети с исторически допустимой общей областью BSC.
/// risk.min_bnb_balance — резерв монеты газа в единицах этой сети (BNB у BSC, ETH у Base и Ethereum): общее значение
/// задано под BSC и площадке другой сети не применяется (аудит исполнения Base/Ethereum 28.11.2026, п. 4).
pub fn local_only(name: &str) -> bool {
    matches!(
        name,
        "risk.min_bnb_balance"
            | "bsc.node_http_url"
            | "bsc.node_http_url_backup"
            | "bsc.node_ws_url"
            | "bsc.node_ws_url_backup"
            | "bsc.receipts_node_urls"
            | "index.network"
            | "venue.enabled"
            // Аудит settle-node п. 10: имя сети площадки DEX в справочнике монет (coins.rs) — только своё значение.
            | "venue.bsc_network"
    )
}

impl ChainMeta {
    /// Сверяет значение, включая уже сохранённое в прежней версии. Агрегатор подписывает только BSC.
    pub fn check(&self, name: &str, value: Option<&Value>) -> Result<(), String> {
        match name {
            "dex.chain" if value.and_then(Value::as_str) != Some(self.chain) => Err(format!(
                "{}: требуется dex.chain = {}",
                self.venue, self.chain
            )),
            "dex.evm_chain_id" if value.and_then(Value::as_u64) != Some(self.evm_chain_id) => {
                Err(format!(
                    "{}: требуется dex.evm_chain_id = {}",
                    self.venue, self.evm_chain_id
                ))
            }
            "dex.gas_mode" if value.and_then(Value::as_str) != Some(self.gas_mode) => Err(format!(
                "{}: требуется dex.gas_mode = {}",
                self.venue, self.gas_mode
            )),
            "exec.via_kyber" if value.and_then(Value::as_bool) == Some(true) => Err(format!(
                "{}: адаптер KyberSwap подписывает транзакции сети BSC (56)",
                self.venue
            )),
            _ => Ok(()),
        }
    }

    /// Конфликтующая идентичность другой площадки. Нельзя регистрировать два владельца сети.
    pub fn overlaps(&self, name: &str, value: Option<&Value>) -> bool {
        match name {
            "dex.chain" => value.and_then(Value::as_str) == Some(self.chain),
            "dex.evm_chain_id" => value.and_then(Value::as_u64) == Some(self.evm_chain_id),
            _ => false,
        }
    }

    /// Перед регистрацией требует явные идентификаторы; в старой базе (решение 531, Store::legacy_base) — и историческую
    /// BSC для записей без сети (решение 516 п. 9). В новой базе сеть по умолчанию — из настроек (core/chain.rs).
    pub fn ready(&self, s: &Store) -> Result<(), String> {
        self.ready_as(s, self.venue)
    }

    pub fn ready_as(&self, s: &Store, venue: &str) -> Result<(), String> {
        let scope = Scope::Venue(venue.into());
        for name in [
            "dex.chain",
            "dex.evm_chain_id",
            "dex.gas_mode",
            "exec.via_kyber",
        ] {
            self.check(name, s.get_exact(name, &scope).as_ref())?;
        }
        let legacy_bsc = |name: &str, scope: Scope| {
            s.get_exact(name, &scope).as_ref().and_then(Value::as_str) == Some("bsc")
        };
        if s.legacy_base()
            && !(legacy_bsc("dex.default_chain", Scope::Global)
                && legacy_bsc("dex.chain", Scope::Venue("bsc_dex".into())))
        {
            return Err(format!(
                "{}: для исторических записей задайте dex.default_chain = bsc и dex.chain = bsc у bsc_dex",
                self.venue
            ));
        }
        Ok(())
    }
}

// Решение 530: зашитой валюты учёта (бывший LEDGER_QUOTE = "USDT") нет — валюта своя у каждой сети
// (settings/net_currency.rs, core/net_cash.rs). Закреплённый контракт расчётной монеты — settlement_pin.rs.
pub use super::settlement_pin::{settlement_contract, uses_settlement_contract};
