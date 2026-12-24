//! Файл: venues/bsc_dex/wallet/read_address.rs
//! Что делает: решение 622 (К23) — адрес кошелька для ЧТЕНИЯ пула (отправитель или аргумент eth_call) и условие подписи:
//! - read_address: секреты открыты — адрес ключа, как раньше; закрыты — адрес из записи кошелька
//!   (settings/accounts/edit_address.rs), чтобы пул читался до ввода пароля. Записи нет — прежний отказ SecretsLocked;
//! - settled: пока адрес в записи не совпал с адресом ключа, подписи нет — пулы, прочитанные под чужим адресом, ещё не
//!   перечитаны (api/wallet_address.rs). Только память, запросов нет.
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
    let w = ctx.wallet()?;
    let Some(a) = recorded(&w) else {
        return Err(locked);
    };
    ctx.settings.accounts().address_given(&w.id);
    // Пароль ввели между двумя строками выше — сверка могла пройти раньше отметки: тогда только ключ.
    match signer::address(ctx) {
        Err(e) if e.code == ErrorCode::SecretsLocked => Ok(a),
        other => other,
    }
}

/// Адрес из записи кошелька. None — нет или не разбирается. Ошибок нет.
fn recorded(w: &Wallet) -> Option<Address> {
    w.address.as_deref()?.parse().ok()
}

/// Что делает: можно ли подписывать этим кошельком (см. шапку). Принимает: окружение, запись кошелька, адрес его ключа.
/// Ошибки: StaleData — в записи адрес другого ключа, пулы ещё не перечитаны (транзакция не подписана).
pub fn settled(ctx: &Ctx, w: &Wallet, key: Address) -> GatewayResult<()> {
    match &w.address {
        Some(a) if recorded(w) != Some(key) => Err(ctx.err(
            ErrorCode::StaleData,
            format!(
                "Кошелёк «{}»: адрес в записи ({a}) не совпал с адресом ключа — пулы перечитываются, до конца сверки подписи нет",
                w.name
            ),
        )),
        _ => Ok(()),
    }
}
