//! Файл: core/cash_return_unasked.rs
//! Что делает: решение 770, П6.4 — часть возврата, чьего вывода ещё не просили (Pending с `unasked`): деньги точно на месте. Таких две: обмен до вывода закончен и маршрут, который
//! при закрытии сделки найти не удалось. Одна часть — одна задача (cash_return_twin.rs lead): второй вывод начать некому.
//! - биржа выключена или убрана из реестра — ответа не будет: сразу «не вернулись, вывода не просили» с кнопками;
//! - справочник сетей не прочитан, нет свежего стакана или K — ждём с причиной в хронологии; будит кадр, K, пересборка справочника, ключи и пауза опроса биржи;
//! - адреса валюты нет — сперва просим пересборку: строки сетей могли прийти раньше адресов, которые ставит она;
//! - после обмена дошло бы меньше минимума депозита — обмена нет, сразу «не вернулись» с той же причиной, что у вывода (cash_return.rs LITTLE);
//! - пары нет, сеть закрыта, адреса так и нет — то же, и человеку одно уведомление (usdt.return_waits): бот продолжит сам, когда появится.
//!
//! Маршрут ищется заново при каждом событии (cash_return_way.rs fresh); нашёлся с обменом — часть меняется, без обмена — уходит. Деньги всё это время в резерве.
//! Кто вызывает: cash_return_job.rs (start: маршрута при закрытии нет), cash_swap/settle.rs (received), cash_swap/run.rs resume (go_on), cash_return_drift.rs (address, tell). От чего зависит: cash_return_way.rs,
//! cash_return_twin.rs, cash_return_job.rs (Job), cash_swap (события, start), registry_sync.rs (enabled), reject_shape.rs. Настройки: venue.enabled; пауза — risk.outcome_poll_s,
//! venue.order_poll_ms.

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::gateway::urgency::{self, Urgency};
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::cash_return_job::{First, Job};
use super::cash_return_parts::{self as parts, Spot};
use super::cash_return_state::{self as st, UsdtReturn, commit};
use super::cash_return_way as way;
use super::cash_route::{Lack, No};
use super::cash_swap::wake::Event;
use super::deal::Deal;
use super::engine::{Core, lk, rd};

/// Чем часть занимается дальше.
enum Next {
    /// Уходит.
    Send(Box<Job>),
    /// Сначала меняется.
    Swap,
}

/// Почему вывода ещё нет.
enum Stay {
    /// Сам бот её не отправит; почему.
    Stop(String),
    Wait(No),
}

/// После перезапуска: все такие части, каждая своей задачей. Ошибок нет.
pub(super) fn go_on(core: &Core) {
    let all: Vec<(String, Spot)> = {
        let deals = lk(&core.inner.deals);
        let mine = |d: &Deal| parts::all(d).into_iter().filter(|p| p.unasked().is_some()).map(|p| (d.id.clone(), p.spot())).collect::<Vec<_>>();
        deals.values().flat_map(mine).collect()
    };
    for (deal, spot) in all {
        received(core, &deal, &spot);
    }
}

/// Вести часть до вывода. Часть уже другая или её ведут — ничего. Принимает: ядро, ID сделки, место части. Ошибок нет.
pub(super) fn received(core: &Core, deal: &str, spot: &Spot) {
    if !waits(core, deal, spot) {
        return;
    }
    let Some(lead) = super::cash_return_twin::lead(core, deal, spot) else { return };
    let (core, deal, spot) = (core.clone(), deal.to_string(), spot.clone());
    tokio::spawn(urgency::scope(Urgency::Trade, async move {
        let next = loop {
            let (c, d, s) = (core.clone(), deal.clone(), spot.clone());
            // Своей задачей: паника внутри не оставит часть без хозяина.
            match tokio::spawn(urgency::scope(Urgency::Trade, async move { drive(&c, &d, &s).await })).await {
                Ok(next) => break next,
                Err(e) if e.is_panic() => {
                    let text = format!("Возврат сделки {deal} прерван ошибкой программы до вывода — продолжаем");
                    core.inner.deps.log(Level::Error, "core.usdt_return", Some(&spot.at.0), text, None).await;
                    super::cash_swap::pause(&core, &spot.at).await;
                }
                Err(_) => return,
            }
        };
        if let Some(Next::Send(job)) = next {
            return Job { lead: Some(lead), ..*job }.start(&core);
        }
        drop(lead);
        match next {
            Some(_) => super::cash_swap::start(&core, &deal, &spot),
            // Часть уже другая. Она меняется — паника могла прийти после записи обмена: начинаем его, второй задачи обмен не даст (Swaps::take). Снова без вывода — ведём.
            None => {
                super::cash_swap::start(&core, &deal, &spot);
                received(&core, &deal, &spot);
            }
        }
    }));
}

/// Вывода этой части ещё не просили. Ошибок нет.
fn waits(core: &Core, deal: &str, spot: &Spot) -> bool {
    lk(&core.inner.deals).get(deal).and_then(|d| parts::part(d, spot)?.unasked()).is_some()
}

/// Ждёт, пока часть можно вести дальше. None — часть уже другая (в том числе закрыта человеком, пока считали маршрут) или стала «не вернулись». Ошибок нет.
async fn drive(core: &Core, deal: &str, spot: &Spot) -> Option<Next> {
    let swaps = &core.inner.swaps;
    // Пока ждём, события считаются и без идущих обменов.
    let _here = swaps.here();
    let mut rebuilt = false;
    loop {
        let d = lk(&core.inner.deals).get(deal).cloned()?;
        let (from, to) = (&spot.at, &d.direction.buy_on);
        let on = [Event::Pairs, Event::Secrets, Event::Rates(from.clone()), Event::Rates(to.clone()), Event::Frame(from.clone()), Event::Frame(to.clone())];
        // Отметка — до проверки: событие между ними не теряется. Сделка читается после неё ещё раз.
        let ticket = swaps.ticket(&on);
        let d = lk(&core.inner.deals).get(deal).cloned()?;
        let (amount, to) = parts::part(&d, spot)?.unasked().map(|(sum, to)| (sum, to.clone()))?;
        let no = match step(core, &d, spot, (amount, &to)).await {
            Ok(next) => return Some(next),
            Err(Stay::Stop(why)) => {
                st::lost(core, deal, amount, spot.clone(), st::Why::unsent(&why), st::If::Unasked).await;
                return None;
            }
            Err(Stay::Wait(no)) => no,
        };
        let ask = no.lack == Lack::Address && !std::mem::replace(&mut rebuilt, true);
        let human = no.lack != Lack::Soon && !ask;
        tell(core, &d, (spot, &to), amount, &no.why, human).await;
        if ask {
            core.request_rebuild();
            swaps.until(&ticket, &on[..1], None).await;
            continue;
        }
        // Кадр стакана вернёт только цену: пары, сети, адреса и K он не даст.
        let on = if human { &on[..4] } else { &on[..] };
        swaps.until(&ticket, on, super::cash_swap::poll(core, &spot.at)).await;
    }
}

/// Один взгляд на часть. Ошибки: Stay — вывода пока нет.
async fn step(core: &Core, d: &Deal, spot: &Spot, (amount, to): (Decimal, &VenueId)) -> Result<Next, Stay> {
    let from = &spot.at;
    if let Some(v) = [from, to].into_iter().find(|v| !super::registry_sync::enabled(core, v)) {
        return Err(Stay::Stop(format!("{} выключена или убрана из бирж бота — вывода не просили, деньги на {}", h::venue(&v.0), h::venue(&from.0))));
    }
    let read = |v: &VenueId| super::daily_venue::is_dex(core, &v.0) || rd(&core.inner.networks).get(v).is_some_and(|rows| !rows.is_empty());
    if let Some(v) = [from, to].into_iter().find(|v| !read(v)) {
        return Err(Stay::Wait(No::soon(format!("справочник сетей {} ещё не прочитан", h::venue(&v.0)))));
    }
    let cur = parts::part(d, spot).and_then(UsdtReturn::cur);
    let swapped = |c: &super::deal_cash::DealCash| c.steps.iter().any(|x| x.at == *from && x.no == spot.no && x.swap.is_some());
    // Обмен до вывода уже был — везём то, что получили: второго обмена на этой стороне нет.
    if let Some(cur) = cur.filter(|_| d.cash.as_ref().is_some_and(|c| !swapped(c))) {
        // K, которого при покупке не было, мог появиться.
        let mut now = d.clone();
        for v in [from, to] {
            super::deal_cash::learn(core, &mut now, v);
        }
        let route = Box::pin(way::fresh(core, &now, from, (cur, amount))).await.map_err(|no| if no.lack == Lack::Little { Stay::Stop(no.why) } else { Stay::Wait(no) })?;
        if let Some(take) = route.take.clone() {
            let text = format!("Маршрут возврата найден: {}", route.words(from, cur));
            let done = commit::commit_sure(core, &d.id, from, |x| {
                if parts::part(x, spot).and_then(UsdtReturn::unasked).is_none() {
                    return;
                }
                super::deal_cash::learned(x, &now);
                x.note(text);
                way::keep(x, spot, route.new);
                parts::put(x, UsdtReturn::change(amount, (cur, &take), spot, to.clone()));
            });
            done.await;
            return Ok(Next::Swap);
        }
        // Запишется вместе со снятой пометкой, перед самым выводом (Job.asked).
        if let Some(x) = lk(&core.inner.deals).get_mut(&d.id) {
            super::deal_cash::learned(x, &now);
            way::keep(x, spot, route.new);
        }
        return Ok(Next::Send(Box::new(job(core, &now, spot, (amount, to))?)));
    }
    address(core, d, (from, to), cur).map_err(|why| Stay::Wait(No { why, lack: Lack::Address }))?;
    Ok(Next::Send(Box::new(job(core, d, spot, (amount, to))?)))
}

/// Известен ли адрес валюты, которая едет: его спрашивает и повтор (cash_return_drift.rs settled). Сеть не определить — причину назовёт сама попытка. Ошибки: адреса нет.
pub(super) fn address(core: &Core, d: &Deal, (from, to): (&VenueId, &VenueId), cur: Option<&str>) -> Result<(), String> {
    let own = super::cex_net::Own::Coin(super::cex_net::of_deal(&core.inner.deps.settings, d));
    let Ok((_, net)) = super::cash_chain::route(core, from, to, own) else { return Ok(()) };
    let Some(cur) = cur.map(str::to_string).or_else(|| super::net_cash::of_tag(core, net.as_ref()).ok()) else { return Ok(()) };
    super::registry_chains::cash_of(core, net.as_ref(), &cur).map(drop)
}

/// Перегон части. Ошибки: кошелька сделки нет.
fn job(core: &Core, d: &Deal, spot: &Spot, (amount, to): (Decimal, &VenueId)) -> Result<Job, Stay> {
    let acc = super::dex_account::of(core, d).map_err(|e| Stay::Stop(format!("перегон не начат: {e}")))?;
    let net = super::cex_net::of_deal(&core.inner.deps.settings, d);
    let cur = super::cash_return_drift::own(core, d, (&spot.at, to), parts::part(d, spot).and_then(UsdtReturn::cur));
    // Общий возврат группы выше максимума вывода — кусками, как и без обмена.
    let cargo = super::cash_return::Cargo { own: super::cex_net::Own::Coin(net), cur: cur.as_deref() };
    let split = d.group.as_ref().map(|_| super::coin_group_flush::return_parts(core, &spot.at, to, amount, cargo).1).unwrap_or_default();
    let pieces: Vec<Decimal> = if split.len() > 1 { split.into_iter().map(|(_, a)| a).collect() } else { vec![] };
    let (to, coin) = (to.clone(), net.cloned());
    Ok(Job { deal: d.id.clone(), amount, from: spot.clone(), to, acc, pieces, tag: String::new(), coin, cur, first: First::Nothing, lead: None, who: super::cash_return::Who::Bot })
}

/// Причина — в хронологию, один раз у этой части: строки части — и есть память о сказанном, она переживает и панику, и перезапуск; у соседней части свои строки. `human` — ещё и
/// уведомление. Числа в причине не в счёт (reject_shape.rs). Ошибок нет.
pub(super) async fn tell(core: &Core, d: &Deal, (spot, to): (&Spot, &VenueId), amount: Decimal, why: &str, human: bool) {
    let cur = parts::part(d, spot).and_then(UsdtReturn::cur).unwrap_or("USDT");
    // Номер места — чтобы не принять за свою строку о такой же другой части.
    let no = spot.no.map(|n| format!(" (часть {n})")).unwrap_or_default();
    let what = format!("{} {}{no}", h::amount(amount, cur), h::route(&spot.at.0, &to.0));
    let next = if human { "бот продолжит сам, когда это появится" } else { "бот продолжит сам" };
    let mine = format!("{}{what} — ", if human { "Возврат ждёт вас: " } else { "Возврат стоит: " });
    let kind = super::reject_shape::shape(why);
    let told = |t: &str| t.strip_prefix(&mine).and_then(|t| t.rsplit_once("; ")).is_some_and(|(had, _)| super::reject_shape::shape(had) == kind);
    if d.timeline.iter().any(|(_, t)| told(t)) {
        return;
    }
    super::cash_return_attempt::note(core, &d.id, &format!("{mine}{why}; {next}")).await;
    if human {
        let tg = h::Msg::event("usdt.return_waits").line(what).reason(why).line(next).id(&d.id).render();
        core.inner.deps.log(Level::Warn, "core.usdt_return", Some(&spot.at.0), format!("Сделка {}: человеку сообщено, что возврат ждёт", d.id), None).await;
        core.inner.deps.notify("usdt.return_waits", Some(&spot.at.0), &tg).await;
    }
}
