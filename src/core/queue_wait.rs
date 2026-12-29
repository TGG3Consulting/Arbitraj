//! Файл: core/queue_wait.rs
//! Что делает: решение 496 — продажа сделки и автоматический перевод из кошелька DEX при остановленной очереди
//! кошелька (отказ QueueHalted: транзакция не подписывалась) ЖДУТ освобождения очереди, а не тратят повторы
//! stuck.unsent_retries_max (в инциденте 04.12.2026 весь запас сгорал за секунды, пока очередь стояла 22 с).
//! Ожидание — по событию очереди кошелька (tick.rs будит Inner.queue_wake), предел — send.queue_max_wait_s площадки от
//! первого отказа цепочки. Итог ожидания:
//! - Free — видели «остановлена», затем очередь перестала быть остановленной: продажа повторяется, счётчик не растёт;
//! - NotHalted — при первом же чтении карта очередей не показывает остановку. Ошибка приходит ядру раньше события очереди (запись:
//!   1,35 мс), поэтому первый раз — одна попытка БЕЗ отметки последней (аудит F-5, К6); второй подряд — последняя попытка;
//! - Expired — срок вышел: одна последняя попытка, её отказ QueueHalted — у автоматики режим застрявшей монеты
//!   (решение 497 Q11), у кнопки — алерт человеку;
//! - NotSet — send.queue_max_wait_s не задана: алерт.
//!
//! Решение 670: тем же кодом QueueHalted адаптер возвращает закрытую продажу Ethereum — её ведёт closed_wait.rs (take).
//! Покупка на DEX и цикл не ждут (отказ сразу, как раньше); ручные «Перевести» / «Перегнать» не ждут.
//! Кто вызывает: sell_next.rs (sale — продолжение продажи), transfers.rs (wait_free — вывод из кошелька DEX).
//! От чего зависит: engine.rs (рынок: карта очередей; Inner.queue_wake), sell_unsent.rs (alert), stuck.rs,
//! manual_sell.rs, manual_outcome.rs, ledger.rs, dex_account.rs, risk_count.rs. Настройки: send.queue_max_wait_s (площадка DEX).

use std::time::{Duration, Instant};

use crate::core::types::{DexAccountId, VenueId, WalletQueueState};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;
use super::sell_unsent::Retry;

/// Чем кончилось ожидание очереди.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// Очередь была остановлена и перестала быть остановленной.
    Free,
    /// Срок вышел: предел, секунды.
    Expired(u64),
    /// send.queue_max_wait_s не задана.
    NotSet,
    /// При первом чтении очередь не остановлена (событие ещё не дошло или остановки нет).
    NotHalted,
}

/// Что делает: ждёт, пока очередь кошелька перестанет быть остановленной. Принимает: ядро, площадку DEX, кошелёк
/// (None — без счёта), начало цепочки ожидания (от него считается предел). Возвращает: Waited. Ошибок нет.
pub async fn wait_free(
    core: &Core,
    venue: &VenueId,
    acc: Option<&DexAccountId>,
    since: Instant,
) -> Waited {
    let at = At {
        venue: Some(&venue.0),
        coin: None,
    };
    let Ok(max_s) = core
        .inner
        .deps
        .settings
        .integer("send.queue_max_wait_s", at)
    else {
        return Waited::NotSet;
    };
    let max = Duration::from_secs(max_s);
    let key = (venue.clone(), acc.cloned());
    let mut seen = false;
    loop {
        // Сначала подписка на событие, потом чтение карты — событие между ними не теряется.
        let wake = core.inner.queue_wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        let halted = matches!(
            crate::market_rd!(core.inner.market).queues.get(&key),
            Some(WalletQueueState::Halted { .. })
        );
        if !halted {
            return if seen {
                Waited::Free
            } else {
                Waited::NotHalted
            };
        }
        seen = true;
        let Some(left) = max.checked_sub(since.elapsed()).filter(|d| !d.is_zero()) else {
            return Waited::Expired(max_s);
        };
        if tokio::time::timeout(left, wake).await.is_err() {
            return Waited::Expired(max_s);
        }
    }
}

/// Что делает: ожидание очереди кошелька переводом из кошелька DEX. Принимает: ядро, площадку-отправителя, кошелёк,
/// состояние цепочки (начало ожидания — от первого отказа, не сбрасывается; «один раз очередь уже была не
/// остановлена»), начало перевода (к нему прибавляется время ожидания). Возвращает: true — перевод повторить (очередь
/// освободилась, либо первый раз она оказалась не остановленной — К6); false — срок вышел, настройка не задана или
/// очередь второй раз подряд не остановлена: дальше обычный разбор ошибки. Ошибок нет.
pub async fn transfer(
    core: &Core,
    venue: &VenueId,
    acc: Option<&DexAccountId>,
    chain: &mut (Option<Instant>, bool),
    started: &mut chrono::DateTime<chrono::Utc>,
) -> bool {
    let since = *chain.0.get_or_insert_with(Instant::now);
    let began = Instant::now();
    let waited = wait_free(core, venue, acc, since).await;
    if let Ok(d) = chrono::Duration::from_std(began.elapsed()) {
        *started += d;
    }
    match waited {
        Waited::Free => {
            chain.1 = false;
            true
        }
        Waited::NotHalted if !chain.1 => {
            chain.1 = true;
            true
        }
        _ => false,
    }
}

/// Что делает: отметки ожидания сделки по итогу ожидания (чистая часть sale). Принимает: сделку, итог. Возвращает:
/// true — продажу повторить; false — не задана настройка (алерт). Ошибок нет.
pub fn mark(deal: &mut Deal, w: Waited) -> bool {
    match w {
        Waited::Free => {
            deal.queue_wait_since = None;
            deal.queue_last_try = false;
            deal.queue_not_halted = false;
        }
        // К6: первый раз — попытка без отметки последней; цепочка начнётся заново, если очередь и правда стоит.
        Waited::NotHalted if !deal.queue_not_halted => {
            deal.queue_not_halted = true;
            deal.queue_wait_since = None;
        }
        Waited::NotHalted | Waited::Expired(_) => deal.queue_last_try = true,
        Waited::NotSet => return false,
    }
    true
}

/// Что делает: продолжение продажи после отказа QueueHalted (см. шапку): последняя попытка уже была — алерт человеку; иначе ожидание и
/// повтор; счётчик stuck.unsent_retries_max не растёт. Принимает: ядро, сделку, ошибку, причину продажи. Ошибок нет.
pub async fn sale(core: &Core, mut deal: Deal, e: &OpError, why: &str) {
    if let Some(reason) = crate::gateway::closed_sale::take(&deal.id) {
        return super::sell_loop::hop(super::closed_next::back(core, deal, e, why, reason)).await;
    }
    if deal.queue_last_try {
        let off =
            "очередь кошелька остановлена дольше send.queue_max_wait_s — бот ждал и не дождался"
                .to_string();
        // Решение 497 (Q11, Р13.10.4): автоматика — не алерт, а режим застрявшей монеты (площадка, перегоны и порог
        // убытка — существующие stuck.*); кнопка человека — алерт, как раньше.
        if why != super::sell::BUTTON {
            deal.queue_wait_since = None;
            deal.queue_last_try = false;
            deal.queue_not_halted = false;
            deal.note(format!("{off} — режим застрявшей монеты"));
            let reason = super::stuck_reason::StuckReason::Unsent(off);
            return super::risk_count::auto(Box::pin(super::stuck::handle(core, deal, reason))).await;
        }
        return give_up(core, deal, e, why, off).await;
    }
    if deal.queue_wait_since.is_none() {
        let text = format!("продажа ждёт очередь кошелька: {e}");
        deal.note(text.clone());
        super::ledger::save(core, &deal).await;
        let line = format!("{}: {text}", deal.id);
        let deps = &core.inner.deps;
        deps.log(
            Level::Warn,
            "core.sell_queue_wait",
            Some(&deal.at.0),
            line,
            None,
        )
        .await;
        // Итог кнопки — один, в конце (решение 235): до конца ожидания он не шлётся.
    }
    let since = *deal.queue_wait_since.get_or_insert_with(Instant::now);
    let acc = super::dex_account::of(core, &deal).ok().flatten();
    let waited = wait_free(core, &deal.at, acc.as_ref(), since).await;
    if !mark(&mut deal, waited) {
        let off =
            "ожидание очереди кошелька не настроено: не задана send.queue_max_wait_s".to_string();
        return give_up(core, deal, e, why, off).await;
    }
    if why == super::sell::BUTTON {
        return super::manual_sell::again(core, deal).await;
    }
    let reason = super::stuck_reason::StuckReason::of_sell(e);
    super::risk_count::auto(Box::pin(super::stuck::handle(core, deal, reason))).await
}

/// Алерт человеку и итог кнопки; отметки ожидания сброшены. Ошибок нет.
async fn give_up(core: &Core, mut deal: Deal, e: &OpError, why: &str, off: String) {
    deal.queue_wait_since = None;
    deal.queue_last_try = false;
    deal.queue_not_halted = false;
    let d = deal.clone();
    super::sell_unsent::alert(core, deal, e, &Retry::Off(off)).await;
    super::manual_outcome::failed(core, &d, why, &e.message).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// К6: ошибка QueueHalted приходит раньше события остановки (запись журнала инцидента: id 26406170 и 26406171 —
    /// 1,35 мс) — первый NotHalted не «последняя попытка»; второй подряд и истёкший срок — последняя; Free сбрасывает
    /// отметки. Сделка — направление BEAT bingx → bsc_dex из записи 20261204224040657BEAT (только id и направление:
    /// проверяются отметки ожидания).
    #[test]
    fn first_not_halted_is_not_the_last_try() {
        use crate::core::types::{Asset, Direction};
        let dir = Direction {
            asset: Asset {
                chain: None,
                ticker: "BEAT".into(),
                contract: None,
            },
            buy_on: VenueId("bingx".into()),
            sell_on: VenueId("bsc_dex".into()),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        };
        // Посылка К6 по записям: остановка очереди (журнал адаптера, id 26406170) раньше первой ошибки QueueHalted
        // ядра (id 26406171) меньше чем на 2 мс — событие могло не успеть дойти до карты очередей.
        let halted = include_str!("../../tests/data/bsc_queue_incident_2026-12-04/channels.txt")
            .lines()
            .find(|l| l.starts_with("26406170 "))
            .unwrap();
        let halted_at = halted.split(' ').nth(1).unwrap();
        let errors =
            include_str!("../../tests/data/bsc_queue_incident_2026-12-04/core_op_errors.jsonl");
        let first: serde_json::Value = errors
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .find(|r| r["id"] == 26406171)
            .unwrap();
        assert!(first["message"].as_str().unwrap().contains("QueueHalted"));
        let error_at = &first["at"].as_str().unwrap()[11..26];
        assert_eq!(
            (halted_at, error_at),
            ("22:40:52.120623", "22:40:52.121973")
        );
        let mut d = Deal::new(
            "20261204224040657BEAT".into(),
            dir,
            serde_json::Value::Null,
            Default::default(),
        );
        assert!(mark(&mut d, Waited::NotHalted));
        assert!(!d.queue_last_try && d.queue_not_halted);
        assert!(mark(&mut d, Waited::NotHalted));
        assert!(d.queue_last_try);
        assert!(mark(&mut d, Waited::Free));
        assert!(!d.queue_last_try && !d.queue_not_halted && d.queue_wait_since.is_none());
        assert!(mark(&mut d, Waited::Expired(120)));
        assert!(d.queue_last_try);
        assert!(!mark(&mut d, Waited::NotSet));
    }
}
