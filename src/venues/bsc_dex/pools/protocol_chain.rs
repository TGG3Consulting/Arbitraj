//! Файл: venues/bsc_dex/pools/protocol_chain.rs
//! Что делает: сеть, в которой развёрнут протокол, контракты которого есть только в одной сети (Ammalgam, Antfarm,
//! Brokerbot, Bundles, DegenSwap, Empire — Ethereum; BunnySwap — Base). Сверка chainId площадки (dex.evm_chain_id) с
//! сетью протокола и понятная причина отказа вместо безымянного «не совпало». Сами chainId — константы
//! settings/evm_profiles.rs (ETHEREUM_MAINNET — EIP-155, BASE_MAINNET — docs.base.org), не настройки: это факт сети.
//! Кто вызывает: pools/{ambient_directory, ammalgam, ammalgam_step, antfarm, antfarm_capacity, antfarm_profile, brokerbot, bundles,
//! bunnyswap, degenswap, empire, ethervista_reserve}.rs; required — ambient_directory.rs.
//! От чего зависит: ctx_chain.rs (chain_id, NAME), settings/evm_profiles.rs.
//! Настройки: dex.evm_chain_id [площадка DEX] (через ctx.chain_id).

use crate::settings::evm_profiles;

use super::super::ctx::Ctx;
use super::super::ctx_chain::NAME;

pub use evm_profiles::{BASE_MAINNET as BASE, ETHEREUM_MAINNET as ETHEREUM};

/// Что делает: сверяет сеть площадки с сетью протокола.
/// Принимает: окружение, название протокола (для текста), chainId сети протокола.
/// Возвращает: None — сеть та; Some — причина: «X есть только в сети Y (chainId N); у площадки P chainId M» или
/// «… chainId не известен (dex.evm_chain_id)». Ошибок нет.
pub fn refusal(ctx: &Ctx, protocol: &str, chain: u64) -> Option<String> {
    let got = ctx.chain_id();
    if got == Some(chain) {
        return None;
    }
    let name = evm_profiles::by_chain_id(chain).map_or("—", |p| p.chain);
    let have = match got {
        Some(id) => format!("chainId {id}"),
        None => format!("chainId не известен ({NAME})"),
    };
    Some(format!(
        "{protocol} есть только в сети {name} (chainId {chain}); у площадки {} {have}",
        ctx.place.id
    ))
}

/// Что делает: та же сверка для набора сетей протокола (EtherVista — Ethereum и Base). Принимает: окружение,
/// chainId сетей. Возвращает: true — сеть площадки среди них. Ошибок нет.
pub fn any_of(ctx: &Ctx, chains: &[u64]) -> bool {
    ctx.chain_id().is_some_and(|id| chains.contains(&id))
}

/// Что делает: chainId площадки или ошибка «не задана dex.evm_chain_id» (поле setting — для повтора, когда зададут).
/// Принимает: окружение, кто спрашивает (для текста). Возвращает: chainId.
/// Ошибки: NotConfigured (setting = dex.evm_chain_id).
pub fn required(ctx: &Ctx, who: &str) -> crate::gateway::errors::GatewayResult<u64> {
    ctx.chain_id().ok_or_else(|| {
        ctx.tag(crate::gateway::errors::GatewayError::not_set(
            None,
            NAME,
            format!(
                "{who}: не задана настройка {NAME} — chainId площадки {}",
                ctx.place.id
            ),
        ))
    })
}
