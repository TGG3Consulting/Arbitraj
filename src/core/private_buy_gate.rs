//! Файл: core/private_buy_gate.rs
//! Что делает: решение 627 (К8) — монета, покупки которой кошельком направления стоят (coin.late_buy) или на паузе после
//! невходов закрытых покупок, отсеивается до расчёта: сделка не открывается, чтобы закрыться отказом адаптера. Причина — у
//! кандидата на экране, как у закрытых входов (withdraw_block.rs). Только покупка на DEX сети Ethereum с продажей на бирже;
//! кругов и других сетей не касается. Всё из памяти. Адаптер проверяет то же перед обменом (venue.rs, closed/path.rs).
//! Кто вызывает: core/profit.rs (до расчёта). От чего зависит: gateway/private_miss.rs, dex_account.rs, settings.
//! Настройки: coin.late_buy [монета]; пауза — send.private_miss_max, send.private_miss_pause_s (ставит адаптер).

use crate::core::types::Direction;
use crate::gateway::private_miss::Who;
use crate::settings::evm_profiles::{ETHEREUM_MAINNET, profile};

use super::engine::Core;

/// Можно ли покупать монету направления его кошельком. Ошибки: причина словами.
pub fn check(core: &Core, d: &Direction) -> Result<(), String> {
    if d.buy_on == d.sell_on || !profile(&d.buy_on.0).is_some_and(|p| p.evm_chain_id == ETHEREUM_MAINNET) {
        return Ok(());
    }
    let wallet = super::dex_account::of_direction_now(core, d);
    let coin = super::coin_key::scope_id(&d.asset);
    let who = Who { venue: &d.buy_on.0, account: wallet.as_ref().map(|w| w.0.as_str()), coin: &coin };
    match who.late(&core.inner.deps.settings, &d.asset.ticker).or_else(|| who.paused(&d.asset.ticker)) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}
