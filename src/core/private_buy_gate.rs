//! Файл: core/private_buy_gate.rs
//! Что делает: решение 627 (К8) — монета, покупки которой кошельком направления стоят (coin.late_buy) или на паузе после
//! невходов закрытых покупок, отсеивается до расчёта: сделка не открывается, чтобы закрыться отказом адаптера. Причина — у
//! кандидата на экране, как у закрытых входов (withdraw_block.rs). Только покупка на DEX сети Ethereum с продажей на бирже;
//! кругов и других сетей не касается. Решение 670: продажа на DEX Ethereum при покупке на бирже — отсев, пока нет строителя, готового
//! взять продажу: купленное было бы нечем продать; покупка на DEX Ethereum — пока нет готового для покупок. Признаки посчитаны при
//! записи настройки (settings/closed_channels.rs) и читаются вместе с coin.late_buy, одним чтением. Всё из памяти. Адаптер проверяет
//! то же перед обменом (venue.rs, closed/path.rs).
//! Кто вызывает: core/profit.rs (до расчёта). От чего зависит: gateway/private_miss.rs, dex_account.rs, settings.
//! Настройки: channel.enabled, channel.url, channel.off_for_sells [строитель]; coin.late_buy [монета]; пауза — send.private_miss_max, send.private_miss_pause_s (ставит адаптер).

use crate::core::types::Direction;
use crate::gateway::private_miss::{LATE, Who};
use crate::settings::closed_channels::{only, purchase, sells_ready};

use super::engine::Core;

/// Можно ли покупать монету направления его кошельком. Ошибки: причина словами.
pub fn check(core: &Core, d: &Direction) -> Result<(), String> {
    if d.buy_on == d.sell_on {
        return Ok(());
    }
    if only(&d.sell_on.0) && !sells_ready(&core.inner.deps.settings) {
        return Err(format!(
            "{}: продажа на {} уходит только строителям блоков, а готового для продаж нет (экран «Каналы отправки»)",
            d.asset.ticker, d.sell_on.0
        ));
    }
    if !only(&d.buy_on.0) {
        return Ok(());
    }
    let wallet = super::dex_account::of_direction_now(core, d);
    let coin = super::coin_key::scope_id(&d.asset);
    let who = Who { venue: &d.buy_on.0, account: wallet.as_ref().map(|w| w.0.as_str()), coin: &coin };
    let (late, ready) = purchase(&core.inner.deps.settings, LATE, &coin);
    match who.stop(late, &d.asset.ticker).or_else(|| who.paused(&d.asset.ticker)) {
        Some(why) => Err(why),
        None if !ready => Err(format!(
            "{}: покупка на {} уходит только строителям блоков, а готового для покупок нет (экран «Каналы отправки»; у площадки — \
             send.private_miss_max и send.private_miss_pause_s)",
            d.asset.ticker, d.buy_on.0
        )),
        None => Ok(()),
    }
}
