//! Файл: core/cash_swap/again.rs
//! Что делает: решение 770, П7.3, часть 3 — прежние ордера обмена, о которых решили «не было» (DealCash.priors): бот ищет их дальше. Нашёлся исполненный, а нового ордера ещё нет — обмен снова
//! ждёт прежний (hand.rs back). Новый уже ушёл — человеку извещение с суммой, в сделку строка; учёт не меняется: деньги поменяли дважды, и чьи они, решает человек. Площадка ответила окончательно или искать
//! уже нечем — строка снимается.
//! Один проход на сделку; поднимается после перезапуска (run.rs resume). Кто вызывает: hand.rs, run.rs, settle.rs (heard). От чего зависит: resolve.rs (whose), hand.rs (back), run.rs (pause), ledger.rs.
//! Настройки: через run.rs — risk.outcome_poll_s, venue.order_poll_ms.

use std::sync::Arc;

use chrono::{TimeDelta, Utc};

use crate::core::cash_return_state::{Change, Prior, Swap};
use crate::core::engine::{Core, lk};
use crate::core::types::TradeResult;
use crate::core::{dex_account, ledger, outcome_resolve};
use crate::gateway::contract::Venue;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::order_proof::OrderFound;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::hand::{back, prior};
use super::resolve::{Whose, whose};
use super::run::{Key, LOG, client, pause, read};

/// Ищет прежние ордера сделки, пока они есть. Уже ищут — ничего. Ошибок нет.
pub(super) fn start(core: &Core, deal: &str) {
    if !core.inner.swaps.seek(deal) {
        return;
    }
    let (core, deal) = (core.clone(), deal.to_string());
    tokio::spawn(async move {
        while let Some(all) = priors(&core, &deal) {
            for x in &all {
                if let Some(end) = look(&core, &deal, x).await {
                    ended(&core, &deal, x, end).await;
                }
            }
            if priors(&core, &deal).is_some() {
                pause(&core, &all[0].at).await;
            }
        }
        core.inner.swaps.sought(&deal);
        // Строка могла появиться, пока задача кончалась.
        if priors(&core, &deal).is_some() {
            start(&core, &deal);
        }
    });
}

/// После перезапуска. Ошибок нет.
pub(super) fn resume(core: &Core) {
    let all: Vec<String> = lk(&core.inner.deals).values().filter(|d| d.cash.as_ref().is_some_and(|c| !c.priors.is_empty())).map(|d| d.id.clone()).collect();
    all.iter().for_each(|id| start(core, id));
}

fn priors(core: &Core, deal: &str) -> Option<Vec<Prior>> {
    let all = lk(&core.inner.deals).get(deal)?.cash.as_ref()?.priors.clone();
    (!all.is_empty()).then_some(all)
}

/// Чем кончился один вопрос о строке.
enum End {
    Found(Box<TradeResult>),
    /// Не исполнился или искать больше нечем.
    Gone,
}

fn key(deal: &str, x: &Prior) -> Key {
    Key { deal: deal.to_string(), spot: x.spot() }
}

async fn venue(core: &Core, deal: &str, x: &Prior) -> Result<Arc<dyn Venue>, GatewayError> {
    if !super::send::on_wallet(core, &x.at) {
        return core.inner.deps.gw.get(&x.at).await;
    }
    dex_account::venue_deal(core, deal, &x.at).await.map_err(|why| GatewayError::new(ErrorCode::VenueNotConnected, Some(x.at.clone()), why))
}

/// Один вопрос о строке. None — спросить ещё. Ошибок нет.
async fn look(core: &Core, deal: &str, x: &Prior) -> Option<End> {
    let Swap::Sent { req, pending, order_id, at, account, .. } = &x.sent else { return Some(End::Gone) };
    let v = venue(core, deal, x).await.ok()?;
    let mut by = order_id.as_ref().map_or_else(|| (**pending).clone(), |id| pending.with_ref(id));
    if super::send::on_wallet(core, &x.at) {
        // Хеша нет — искать нечем: уход с кошелька бот проверил и при нажатии, и перед новым обменом.
        if by.venue_ref.is_none() {
            return Some(End::Gone);
        }
    } else {
        if matches!(whose(v.as_ref(), account.as_ref(), client(&x.sent).unwrap_or_default()), Whose::Other | Whose::Locked) {
            return None;
        }
        // Память биржи вышла — её ответы о таком ID больше ничего не значат.
        if v.order_proof().is_some_and(|p| Utc::now() >= *at + TimeDelta::milliseconds(i64::try_from(p.memory_ms).unwrap_or(i64::MAX / 2))) {
            return Some(End::Gone);
        }
        match v.find_order(&by, *at).await {
            Ok(OrderFound::There(id)) => by = by.with_ref(&id),
            Ok(OrderFound::Absent) => return None,
            // По своему ID она не ищет — остаётся общий поиск ниже.
            Err(e) if e.code == ErrorCode::NotApplicable => {}
            Err(_) => return None,
        }
    }
    match v.resolve_trade((**req).clone(), &by).await {
        Ok(Some(r)) if !r.filled_qty.is_zero() => Some(End::Found(Box::new(r))),
        Ok(Some(_)) => Some(End::Gone),
        Ok(None) => None,
        Err(e) if outcome_resolve::definitive(&e) || e.code == ErrorCode::NotApplicable => Some(End::Gone),
        Err(_) => None,
    }
}

/// Ответ площадки о строке. Ошибок нет.
async fn ended(core: &Core, deal: &str, x: &Prior, end: End) {
    match end {
        End::Found(r) => came(core, deal, x, &r).await,
        // Пока новый ордер не записан, строка нужна: по ней прежний проверяют ещё раз (wallet.rs) и берут его ID (hand.rs same_id).
        End::Gone if waits(core, deal, x) => {}
        End::Gone => {
            drop_row(core, deal, x).await;
        }
    }
}

fn waits(core: &Core, deal: &str, x: &Prior) -> bool {
    let key = key(deal, x);
    read(core, &key).is_some_and(|c| client(&c.step).is_none() && prior(core, &key, &c).as_ref() == Some(x))
}

/// Возвращает: строка была. Ошибок нет.
async fn drop_row(core: &Core, deal: &str, x: &Prior) -> bool {
    let had = lk(&core.inner.deals).get_mut(deal).and_then(|d| d.cash.as_mut()).is_some_and(|cash| {
        let n = cash.priors.len();
        cash.priors.retain(|p| p != x);
        cash.priors.len() < n
    });
    ledger::save_now(core, deal).await;
    had
}

/// Прежний ордер исполнился. Нового ещё нет — обмен снова ждёт прежний, и его итог идёт в учёт обычным путём. Новый уже есть — деньги поменяны дважды: извещение и строка хронологии, учёт прежний. Ошибок нет.
async fn came(core: &Core, deal: &str, x: &Prior, r: &TradeResult) {
    if back(core, &key(deal, x), x, "прежний ордер всё-таки исполнился").await {
        return;
    }
    let (at, id) = (&x.at, client(&x.sent).unwrap_or_default());
    let text = format!(
        "Прежний обмен {} → {} на {} всё-таки исполнился: {} по {}, на {} (ордер {id}, {}). Деньги поменяны дважды, в учёт сделки он не вошёл — сверьте остатки",
        x.give,
        x.take,
        h::venue(&at.0),
        r.filled_qty.normalize(),
        r.avg_price.normalize(),
        (r.filled_qty * r.avg_price).round_dp(4).normalize(),
        r.venue_ref
    );
    // Итог мог прийти сразу двумя путями, а сказать надо один раз: говорит тот, кто снял строку.
    if !drop_row(core, deal, x).await {
        return;
    }
    core.inner.deps.log(Level::Error, LOG, Some(&at.0), format!("Сделка {deal}: {text}"), None).await;
    crate::core::cash_return_attempt::note(core, deal, &text).await;
    let tg = h::Msg::event("usdt.swap_waits").line("Нашёлся прежний обмен").reason(&text).line("учёт не изменён").id(deal).render();
    core.inner.deps.notify("usdt.swap_waits", Some(&at.0), &tg).await;
}

/// Итог ордера `sent` пришёл, когда часть уже занята другим: его искала и задача обмена (settle.rs). Это прежний ордер — как came; иначе его итог уже в учёте. Ошибок нет.
pub(super) async fn heard(core: &Core, key: &Key, sent: &Change, r: &TradeResult) {
    let id = client(&sent.step);
    let found = priors(core, &key.deal).into_iter().flatten().find(|x| x.spot() == key.spot && client(&x.sent) == id);
    if let Some(x) = found {
        came(core, &key.deal, &x, r).await;
    }
}
