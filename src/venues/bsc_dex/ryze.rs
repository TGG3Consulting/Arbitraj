//! Спотовый AMM Ryze. EIP‑712 и выплаты собственному кошельку сверяются с исполненной заявкой в batch.
// Домен EIP-712 размещённого Ryze MultiHopRouter на Base Mainnet.
// https://documentation.ryze.pro/abi/amm/MultiHopRouter.json
// Аудит settle-node п. 5: chainId — из профиля сети Base (profile_chain.rs, settings/evm_profiles.rs), не числом.
const CHAIN_ID: u64 = super::profile_chain::BASE;

pub(crate) mod book;
mod budget;
mod budget_window;
mod declined;
pub(crate) mod chain;
pub(crate) mod deployment;
pub(crate) mod execute;
pub mod fill;
pub mod http;
pub mod ledger;
pub(crate) mod market;
pub mod price;
mod preflight;
pub(crate) mod recovery;
pub(crate) mod routing;
mod result;
mod other;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod relay_tests;
#[cfg(test)]
mod price_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod quote_replay_tests;
#[cfg(test)]
mod result_tests;
#[cfg(test)]
mod router_budget_tests;
pub(crate) mod tokens;
pub mod wire;
