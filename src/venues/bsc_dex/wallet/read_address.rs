//! Файл: venues/bsc_dex/wallet/read_address.rs
//! Что делает: решение 622 (К23) — адрес кошелька для ЧТЕНИЯ пула (отправитель или аргумент eth_call) и условие подписи:
//! - read_address: секреты открыты — адрес ключа, как раньше; закрыты — адрес из записи кошелька
//!   (settings/accounts/edit_address.rs), чтобы пул читался до ввода пароля. Записи нет — прежний отказ SecretsLocked;
//! - settled: адрес в записи оказался чужим — подписи нет на той площадке, которая ещё не сняла прочитанное под ним
//!   (api/wallet_address.rs); зависшая площадка другие не держит. Только память, запросов нет.
//!
//! Сделка по адресу из записи невозможна: подпись, очередь и адрес депозита берут ключ (wallet/signer.rs).
//! Кто вызывает: pools/* (чтение пулов, которым нужен адрес кошелька), wallet/signer.rs (settled).
//! От чего зависит: ctx_wallet.rs (кошелёк окружения), wallet/signer.rs, settings/accounts/edit_address.rs.
//! Настройки: нет.

use alloy_primitives::Address;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::accounts::Wallet;

use super::super::ctx::Ctx;
use super::signer;

/// Что делает: адрес кошелька окружения для чтения пула (см. шапку). Ошибки: как у signer::address; SecretsLocked —
/// секреты закрыты, а адреса в записи нет.
pub fn read_address(ctx: &Ctx) -> GatewayResult<Address> {
    let locked = match signer::address(ctx) {
        Err(e) if e.code == ErrorCode::SecretsLocked => e,
        other => return other,
    };
    // Сначала отметка, потом адрес: сверка меняет память, потом смотрит отметки — чужой адрес без отметки не уйдёт.
    ctx.settings.accounts().address_given(&ctx.wallet()?.id);
    let Some(a) = recorded(&ctx.wallet()?) else {
        return Err(locked);
    };
    match signer::address(ctx) {
        Err(e) if e.code == ErrorCode::SecretsLocked => Ok(a),
        other => other,
    }
}

/// Адрес из записи кошелька. None — нет или не разбирается. Ошибок нет.
fn recorded(w: &Wallet) -> Option<Address> {
    w.address.as_deref()?.parse().ok()
}

/// Что делает: можно ли подписывать этим кошельком на этой площадке (см. шапку). Принимает: окружение, запись кошелька,
/// адрес его ключа. Ошибки: StaleData — запись ещё не сверена или пулы площадки ещё не сняты (транзакция не подписана).
pub fn settled(ctx: &Ctx, w: &Wallet, key: Address) -> GatewayResult<()> {
    let same = w.address.is_none() || recorded(w) == Some(key);
    if same && ctx.settings.accounts().address_open(&w.id, ctx.place.id) {
        return Ok(());
    }
    Err(ctx.err(
        ErrorCode::StaleData,
        format!(
            "Кошелёк «{}»: адрес в записи был не от этого ключа — пулы, прочитанные под ним, ещё не сняты, подписи здесь нет",
            w.name
        ),
    ))
}
