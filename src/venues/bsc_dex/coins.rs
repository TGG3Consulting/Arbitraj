//! Файл: venues/bsc_dex/coins.rs
//! Что делает: справочник монет DEX для контракта coin_networks — монеты, у которых найдены пулы с USDT
//! (достоверные, из реестра пулов), в сети BSC. Кошелёк — свой адрес в сети: принять и отправить токен можно всегда
//! (ERC-20 transfer, https://eips.ethereum.org/EIPS/eip-20); налог на перевод проверяет check/* (шаг 1c),
//! стоимость перевода — withdraw_cost (шаг 1d). Комиссии вывода «как у биржи» у кошелька нет.
//! До subscribe_market реестр пуст, и справочник пуст: ядро сначала подписывается, потом берёт справочник —
//! так подтвердил техлид (Issue #7).
//! Сеть монеты: площадка не в сети по умолчанию — dex.chain (аудит settle-node п. 4), иначе без сети, как раньше.
//! Кто вызывает: mod.rs (coin_networks).
//! От чего зависит: ctx.rs, ctx_place.rs (default_chain), pools/registry.rs.
//! Настройки: venue.bsc_network [bsc_dex] — как называть сеть BSC в справочнике; dex.chain, dex.default_chain
//! (через default_chain).

use std::collections::BTreeMap;

use chrono::Utc;

use crate::core::types::{Asset, ChainId, CoinNetworkInfo};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::pools::registry::Registry;

/// Монеты с достоверными пулами. Сеть монеты (Asset.chain) — аудит settle-node п. 4: площадка в сети по умолчанию
/// (одна площадка DEX или dex.chain = dex.default_chain) — None, как раньше (справочник BSC прежний); площадка другой
/// сети (Base, Ethereum) — Some(dex.chain), тот же канонический вид, что у ядра (core/chain.rs chain_at, tag): запись
/// сверяется ядром по сети и адресу (core/precheck.rs), а адрес в другой сети — другая монета (core/net_chain.rs).
/// Ошибки: NotConfigured (venue.bsc_network; при нескольких площадках — dex.chain, dex.default_chain).
pub fn networks(ctx: &Ctx, reg: &Registry) -> GatewayResult<Vec<CoinNetworkInfo>> {
    let network = ctx.text("venue.bsc_network")?;
    let chain = if ctx.default_chain()? {
        None
    } else {
        Some(ChainId(ctx.text("dex.chain")?))
    };
    let mut coins = BTreeMap::new();
    for r in reg.refs() {
        if let Some(e) = reg.get(&r)
            && e.valid
        {
            // Решение 211: ключ — адрес; два токена с одним тикером — две монеты, не одна.
            coins.entry(e.coin).or_insert_with(|| e.ticker.clone());
        }
    }
    Ok(coins
        .into_iter()
        .map(|(addr, ticker)| CoinNetworkInfo {
            venue: ctx.venue(),
            asset: Asset {
                chain: chain.clone(),
                ticker,
                contract: Some(addr),
            },
            network: network.clone(),
            deposit_enabled: true,
            withdraw_enabled: true,
            withdraw_fee: None,
            use_net_withdrawal_budget: false,
            withdraw_fee_pct: None,
            withdraw_min: None,
            withdraw_max: None,
            deposit_min: None,
            deposit_confirmations: None,
            withdraw_precision: None,
            withdraw_step: None,
            updated_at: Utc::now(),
        })
        .collect())
}
