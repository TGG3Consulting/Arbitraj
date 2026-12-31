//! Файл: core/cash_return_state/trace.rs
//! Что делает: решение 624 — чем после перезапуска найти вывод возврата USDT сделки, который площадка приняла:
//! - keep — след вывода (ID площадки, хеш, комиссия — cash_transfer/clue.rs) в записи «вывод принят» (Deal.usdt_accepted);
//! - guess — запись старше этого решения (ни ID, ни хеша): просьба площадке найти вывод по номеру перевода и времени сделки.
//!
//! Кто вызывает: cash_transfer/clue.rs (keep), search.rs (keep, guess), restart.rs (coin).
//! От чего зависит: cash_accepted.rs (persist), cash_return_hold.rs (owner_of), cash_return.rs (route_in),
//! precheck_deposit.rs, transfers.rs (network), gateway/pending.rs. Настройки: нет.

use crate::core::cash_transfer::clue::Clue;
use crate::core::cex_net::Own;
use crate::core::engine::{Core, lk};
use crate::core::types::{Asset, WithdrawRequest};
use crate::gateway::pending::PendingRef;

use super::search::Lost;

/// Меняет след принятого вывода и ставит сделку на запись (перевод её не ждёт). Принимает: ядро, ID перегона, правку.
/// Возвращает: новый след; None — принятого вывода с этим ID нет (перевод монеты, ручной перевод). Ошибок нет.
pub fn keep(core: &Core, relay: &str, change: impl FnOnce(&mut Clue)) -> Option<Clue> {
    let deal = crate::core::cash_return_hold::owner_of(core, relay)?;
    let clue = {
        let mut deals = lk(&core.inner.deals);
        let a = deals.get_mut(&deal)?.usdt_accepted.iter_mut().find(|a| a.relay == relay)?;
        change(&mut a.clue);
        a.clue.clone()
    };
    let core = core.clone();
    tokio::spawn(async move { crate::core::cash_accepted::persist(&core, &deal).await });
    Some(clue)
}

/// Монета перевода. Ошибки: текст — сеть или монета ещё не известны.
pub(super) fn coin(core: &Core, x: &Lost) -> Result<Asset, String> {
    crate::core::cash_return::route_in(core, &x.from, &x.to, Own::Coin(x.chain.as_ref()), x.cur.as_deref())
}

/// След старой записи (см. шапку). Принимает: ядро, вывод. Ошибки: текст — сеть или монета ещё не известны.
pub(super) fn guess(core: &Core, x: &Lost) -> Result<Clue, String> {
    let coin = coin(core, x)?;
    let req = WithdrawRequest {
        venue: x.from.clone(),
        asset: crate::core::venue_ticker::on_venue(core, &coin, &x.from),
        network: crate::core::transfers::network(core, &coin, &x.from)?,
        // Адрес в поиске не участвует: приход проверяется на своём кошельке.
        address: String::new(),
        amount: x.qty,
        deal_id: x.relay.clone(),
    };
    let on = crate::core::precheck_deposit::target_on(core, &coin, &x.to)?.on;
    let by_deal = PendingRef { sent_at_s: Some(x.since.timestamp()), ..PendingRef::default() };
    Ok(Clue { coins: Some(Box::new((coin, on))), ask: Some(Box::new((req, by_deal))), ..Clue::default() })
}
