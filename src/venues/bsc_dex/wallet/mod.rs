//! Файл: venues/bsc_dex/wallet/mod.rs
//! Что делает: кошелёк бота в сети BSC — ключ и подпись, строгая очередь транзакций, балансы, ожидаемые поступления,
//! изменения баланса событиями (решение 76).
//! Кто вызывает: mod.rs, connection.rs, exec/*, send/*, quote/*, resubscribe.rs.
//! От чего зависит: ctx.rs, node/*.
//! Настройки: нет своих; секрет bsc_dex.wallet_key.

pub mod allow_cache;
pub mod approve;
pub mod approve_ahead;
pub mod approve_executor;
pub(super) mod approve_sim;
pub mod auto_release;
mod auto_release_hashes;
mod atomic_release;
mod preintent_recover;
pub mod balances;
pub mod closed_row;
pub mod balances_mc;
pub mod balances_token;
pub mod deposit;
mod deposit_log;
pub mod events;
pub mod events_lift;
pub mod events_log;
pub mod events_native;
pub mod events_ready;
pub mod events_tx;
pub mod inflows;
pub mod left;
pub mod native_status;
pub mod nonce;
pub mod queue_ref;
pub mod queue_stall;
pub mod queue_lock_wait;
pub mod read_address;
pub mod nonce_find;
pub mod persist;
pub mod queue_store;
pub mod queue_watch;
pub(super) mod scaled_credit;
pub mod signer;
#[cfg(feature = "rec579")]
pub mod signer_watch;
pub mod transfer;
pub mod transfer_cost;
pub mod transfer_status;
