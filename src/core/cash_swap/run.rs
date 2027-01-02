//! Файл: core/cash_swap/run.rs
//! Что делает: решение 770, проект 6.3 — задача одного обмена. Каждый круг читает записанный шаг и делает следующий: ордера нет — send.rs, ордер ушёл — resolve.rs, на кошельке DEX — wallet.rs;
//! обмен закончен или часть забрал человек — задача кончается. На одну часть — одна задача. Упала — поднимается снова после паузы опроса: шаг записан, а ордер этого
//! процесса она только ищет.
//! После перезапуска (resume) продолжаются все обмены из базы; ордер, записанный прежним процессом, помечен — только у него «ордера не было» можно доказать.
//! Кто вызывает: ledger_load.rs (resume); start — cash_return_job.rs (закрытие). От чего зависит: cash_return_state (Change), ledger.rs (save_now), wake.rs.
//! Настройки: risk.outcome_poll_s, venue.order_poll_ms — пауза опроса биржи.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::core::cash_return_parts::{self as parts, Spot};
use crate::core::cash_return_state::converting::WaitFor;
use crate::core::cash_return_state::{Change, Swap};
use crate::gateway::contract::VenueKind;
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::ledger;
use crate::core::types::{OwnPx, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::urgency::{self, Urgency};
use crate::notify::human as h;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::resolve::Hunt;
use super::wake::{Event, Ticket};

/// Код журнала обмена.
pub(super) const LOG: &str = "core.usdt_swap";

/// Чья часть меняется.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub deal: String,
    pub spot: Spot,
}

/// Что задача помнит между ордерами; в базе этого нет.
#[derive(Debug, Default)]
pub(super) struct Local {
    /// Когда биржа ответила о прошлом ордере: следующему нужен стакан новее — в прежнем лежат уровни, которые он съел.
    pub after: Option<DateTime<Utc>>,
    /// Когда после этого ответа стакан уже спрашивали запросом.
    pub asked_at: Option<Instant>,
    /// Лучшие цены, при которых ордер ставить незачем, и до какого времени; None — паузы у биржи нет: до первого исполнения. Другая цена записей не стирает: иначе цена, скачущая между
    /// двумя, обошла бы предел.
    pub shut: Vec<(OwnPx, Option<Instant>)>,
    /// Лучшая цена стакана, по которому посчитан последний ордер.
    pub best: Option<OwnPx>,
    /// Лучшая цена, при которой последний ордер исполнил ноль. None — нуля не было или после него было исполнение.
    pub zero_at: Option<OwnPx>,
    /// Ответов HTTP 403 подряд.
    pub denied: u32,
    /// Отказов по цене подряд.
    pub off: u32,
    /// Кошелёк DEX: разрешение на валюту уже спрошено — вторую подряд транзакцию разрешения не шлём.
    pub approved: bool,
    /// Отказ чтения или подготовки ордера: разбирают его вне очереди обменов.
    pub heard: Option<GatewayError>,
    /// Отметка событий до ордера, исход которого ищет resolve.rs: событие между ордером и ответом не теряется.
    pub ticket: Option<Ticket>,
    /// О нулях подряд человеку уже сказано.
    pub told: bool,
    /// Прежний ID для новой попытки: биржа повтор отклонит сама (OrderProof.same_id).
    pub same_id: Option<String>,
}

impl Local {
    /// Биржа ответила об ордере: прежние кадры стакана больше не годятся. Ошибок нет.
    pub fn answered(&mut self) {
        (self.after, self.asked_at) = (Some(Utc::now()), None);
    }

    /// При этой лучшей цене ордеров пока не ставим. Бессрочная запись срока не получает. Ошибок нет.
    pub fn close(&mut self, px: OwnPx, until: Option<Instant>) {
        if !self.shut.contains(&(px, None)) {
            self.shut.retain(|(x, _)| *x != px);
            self.shut.push((px, until));
        }
    }

    /// Закрыта ли цена: Some(None) — бессрочно, Some(остаток) — ещё столько. Ошибок нет.
    pub fn closed(&self, px: OwnPx) -> Option<Option<Duration>> {
        let (_, until) = self.shut.iter().find(|(x, _)| *x == px)?;
        let left = until.map(|t| t.saturating_duration_since(Instant::now()));
        left.is_none_or(|x| !x.is_zero()).then_some(left)
    }

    /// Биржа исполнила ордер: счёт нулей и закрытые цены — с начала. Ошибок нет.
    pub fn filled(&mut self) {
        (self.zero_at, self.told) = (None, false);
        self.shut.clear();
    }
}

/// Начинает обмен части, если его ещё никто не ведёт. Часть не меняется — ничего. Принимает: ядро, ID сделки, место части. Ошибок нет.
pub fn start(core: &Core, deal: &str, spot: &Spot) {
    spawn(core, Key { deal: deal.to_string(), spot: spot.clone() }, None);
}

/// После перезапуска: все обмены из учёта и память о том, что держат сделки (wake.rs). Ошибок нет.
pub fn resume(core: &Core) {
    super::wake::remember(core);
    let all: Vec<(Key, Change)> = {
        let deals = lk(&core.inner.deals);
        let swaps = |d: &Deal| parts::all(d).into_iter().filter_map(|p| p.swap()).map(|c| (Key { deal: d.id.clone(), spot: c.spot() }, c)).collect::<Vec<_>>();
        deals.values().flat_map(swaps).collect()
    };
    for (key, c) in all {
        let old = client(&c.step).map(str::to_string);
        spawn(core, key, old);
    }
    super::again::resume(core);
    crate::core::cash_return_unasked::go_on(core);
}

/// ID отправленного ордера. Ошибок нет.
pub(super) fn client(step: &Swap) -> Option<&str> {
    match step {
        Swap::Sent { req, .. } => req.client_id.as_deref(),
        Swap::Ready { .. } | Swap::Refused { .. } | Swap::Human { .. } => None,
    }
}

/// Задача обмена; `old` — ID ордера, который отправил прежний процесс.
fn spawn(core: &Core, key: Key, mut old: Option<String>) {
    if !core.inner.swaps.take(&key.deal, &key.spot) {
        return;
    }
    let core = core.clone();
    tokio::spawn(async move {
        loop {
            let (c, k, was) = (core.clone(), key.clone(), old.take());
            // Своей задачей: паника внутри не уносит обмен с собой.
            let done = tokio::spawn(urgency::scope(Urgency::Trade, async move { drive(&c, &k, was).await })).await;
            if done.is_err_and(|e| e.is_panic()) {
                let text = format!("Обмен сделки {} прерван ошибкой программы — продолжаем с записанного шага", key.deal);
                core.inner.deps.log(Level::Error, LOG, Some(&key.spot.at.0), text, None).await;
                rest(&core, &key.spot.at).await;
                continue;
            }
            core.inner.swaps.free(&key.deal, &key.spot);
            // Новый обмен этой части мог начаться, пока место было занято.
            let again = read(&core, &key).is_some_and(|c| !for_human(&c.step));
            if !again || !core.inner.swaps.take(&key.deal, &key.spot) {
                // Обмен кончился, чем бы ни кончился: пора узнать о прежних ордерах.
                super::again::start(&core, &key.deal);
                return;
            }
        }
    });
}

/// Дальше решает только человек: автомату делать нечего.
fn for_human(step: &Swap) -> bool {
    match step {
        Swap::Human { maybe_sent, .. } => *maybe_sent,
        Swap::Sent { ask, .. } => ask.is_some(),
        Swap::Refused { wait, .. } => *wait == WaitFor::Person,
        Swap::Ready { .. } => false,
    }
}

/// Круги обмена до его конца. Ошибок нет.
async fn drive(core: &Core, key: &Key, mut old: Option<String>) {
    let mut local = Local::default();
    // Сколько ищем ордер, пока площадки нет.
    let mut away: Option<Hunt> = None;
    while let Some(c) = read(core, key) {
        // Решает человек — до всего прочего: иначе причина «площадки нет» стёрла бы этот шаг, и бот пошёл бы дальше сам.
        if matches!(c.step, Swap::Refused { wait: WaitFor::Person, .. } | Swap::Human { maybe_sent: true, .. }) {
            return;
        }
        // Проедет ли то, что получим: вывод закрылся, а денег ещё не меняли — маршрут другой (cash_return_way.rs).
        if client(&c.step).is_none() {
            use crate::core::cash_return_way::{Recheck, recheck};
            let ticket = super::send::ticket(core, &c);
            match Box::pin(recheck(core, &key.deal, &c)).await {
                Recheck::Go => {}
                Recheck::Changed => {
                    super::settle::onward(core, key);
                    continue;
                }
                Recheck::Wait(why, pause) => {
                    let stop = super::send::Stop::Wait(Box::new(Swap::Ready { why: Some(why) }), vec![Event::Pairs, Event::Secrets], pause);
                    super::send::rest(core, key, &ticket, stop).await;
                    continue;
                }
            }
        }
        let wallet = match crate::core::trade_ops::kind(core, &c.at) {
            Ok(kind) => kind == VenueKind::Dex,
            // Площадка не подключена: чем меняют, неизвестно. Причина — в записи; у отправленного — человек, как у любого поиска.
            Err(why) if client(&c.step).is_some() => {
                let e = GatewayError::new(ErrorCode::VenueNotConnected, Some(c.at.clone()), why);
                away.get_or_insert_with(Hunt::new).lost(core, key, &c, &e).await;
                rest(core, &c.at).await;
                continue;
            }
            Err(why) => {
                let ticket = super::send::ticket(core, &c);
                super::send::rest(core, key, &ticket, super::send::later(core, &c, why)).await;
                continue;
            }
        };
        match &c.step {
            Swap::Sent { .. } if wallet => {
                let past = old.take().is_some_and(|id| client(&c.step) == Some(&id));
                if !super::wallet::follow(core, key, &c, past, &mut local).await {
                    return;
                }
            }
            Swap::Ready { .. } | Swap::Refused { .. } | Swap::Human { .. } if wallet => super::wallet::attempt(core, key, &c, &mut local).await,
            Swap::Ready { .. } | Swap::Refused { .. } | Swap::Human { .. } => super::send::attempt(core, key, &c, &mut local).await,
            Swap::Sent { .. } => {
                let past = old.take().is_some_and(|id| client(&c.step) == Some(&id));
                if !super::resolve::follow(core, key, &c, past, &mut local).await {
                    return;
                }
            }
        }
    }
}

/// Обмен части по учёту. None — части нет или она уже не меняется. Ошибок нет.
pub(super) fn read(core: &Core, key: &Key) -> Option<Change> {
    lk(&core.inner.deals).get(&key.deal).and_then(|d| parts::part(d, &key.spot)?.swap())
}

/// Тот же ли это шаг: у отправленного — ордер с тем же ID (номер и пометка могли дописаться), у прочих — всё. Ошибок нет.
pub(super) fn same(now: &Change, was: &Change) -> bool {
    match (client(&now.step), client(&was.step)) {
        (Some(a), Some(b)) => a == b && now.n == was.n,
        _ => now == was,
    }
}

/// Меняет шаг обмена под замком учёта, если он всё ещё `was`, и сохраняет. Возвращает: None — шаг уже другой, ничего не сделано; Some(ошибка базы). Ошибок нет.
pub(super) async fn edit(core: &Core, key: &Key, was: &Change, f: impl FnOnce(&mut Deal, &mut Change)) -> Option<Option<String>> {
    {
        let mut deals = lk(&core.inner.deals);
        let d = deals.get_mut(&key.deal)?;
        let mut c = parts::part(d, &key.spot)?.swap().filter(|c| same(c, was))?;
        f(d, &mut c);
        parts::put(d, c.into());
    }
    Some(ledger::save_now(core, &key.deal).await)
}

/// Как часто спрашивать биржу: risk.outcome_poll_s, иначе venue.order_poll_ms. None — не задано ни то ни другое. Ошибок нет.
pub(in crate::core) fn poll(core: &Core, v: &VenueId) -> Option<Duration> {
    let (s, at) = (&core.inner.deps.settings, At { venue: Some(&v.0), coin: None });
    let every = s.integer("risk.outcome_poll_s", at).map(Duration::from_secs);
    every.or_else(|_| s.integer("venue.order_poll_ms", at).map(Duration::from_millis)).ok()
}

/// Пауза опроса; не задана — до смены справочника или ключей. Ошибок нет.
pub(super) async fn rest(core: &Core, v: &VenueId) {
    let (s, on) = (&core.inner.swaps, [Event::Pairs, Event::Secrets]);
    s.until(&s.ticket(&on), &on, poll(core, v)).await;
}

/// То же для ждущего вне обмена (вывод полученного): пока он ждёт, события считаются и без идущих обменов. Ошибок нет.
pub(in crate::core) async fn pause(core: &Core, v: &VenueId) {
    let _here = core.inner.swaps.here();
    rest(core, v).await;
}

/// Человеку: обмен сам не закончится или бот не знает исхода. Принимает: обмен, что случилось, что бот делает дальше. Ошибок нет.
pub(super) async fn call(core: &Core, key: &Key, c: &Change, why: &str, next: &str) {
    let what = format!("{} → {} на {}", h::amount(c.left(), &c.give), c.take, h::venue(&c.at.0));
    let text = format!("Сделка {}: обмен выручки {what} ждёт — {why}; {next}", key.deal);
    core.inner.deps.log(Level::Warn, LOG, Some(&c.at.0), text, None).await;
    let tg = h::Msg::event("usdt.swap_waits").line(format!("Обмен {what}")).reason(why).line(next).id(&key.deal).render();
    core.inner.deps.notify("usdt.swap_waits", Some(&c.at.0), &tg).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(x: i64) -> OwnPx {
        OwnPx::for_test(x.into())
    }

    /// Закрытая цена не открывается от другой цены; бессрочная не получает срока; исполнение открывает все.
    #[test]
    fn closed_prices() {
        let (soon, gone) = (Instant::now() + Duration::from_secs(60), Instant::now());
        let mut x = Local::default();
        assert_eq!(x.closed(px(1)), None);
        x.close(px(1), None);
        x.close(px(2), Some(soon));
        x.close(px(3), Some(gone));
        assert_eq!(x.closed(px(1)), Some(None));
        assert!(x.closed(px(2)).flatten().is_some_and(|left| left > Duration::from_secs(50)));
        assert_eq!(x.closed(px(3)), None, "срок вышел");
        x.close(px(1), Some(gone));
        assert_eq!(x.closed(px(1)), Some(None), "бессрочная срока не получает");
        x.close(px(3), Some(soon));
        assert!(x.closed(px(3)).is_some() && x.shut.len() == 3);
        x.filled();
        assert!([1, 2, 3].iter().all(|n| x.closed(px(*n)).is_none()));
    }
}
