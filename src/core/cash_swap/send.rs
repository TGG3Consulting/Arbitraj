//! Файл: core/cash_swap/send.rs
//! Что делает: решение 770, проект 6.3 и 6.5 — ордер обмена. По порядку: пара у биржи, стакан новее прошлого ответа, хватает ли суммы на ордер, свободные деньги на
//! торговом счёте минус чужие резервы (visible.rs), объём и лимит (qty.rs), правила биржи и свой ID (prepare_order), запись ID в базу и только потом отправка.
//! База записи не приняла — ордера нет. Обмены одной валюты на одной бирже проходят это по одному: иначе двое взяли бы одни деньги.
//! Чего не хватает — причина в записи (на экране) и событие, которое разбудит (wake.rs); отметка событий берётся до проверки.
//! Отказ биржи названным кодом — новый ордер после события; ответа нет или он неясен — ордер ищет resolve.rs, нового этот процесс не поставит.
//! Кто вызывает: run.rs. От чего зависит: cash_route.rs (пара), exec_book.rs (стакан), free_cash.rs (память остатка), gateway/{contract, order_mark}.rs, settle.rs.
//! Настройки: venue.rate_limit_pause_ms, venue.balance_events; через них — venue.book_stale_ms, venue.quote_asset.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::cash_return_parts as parts;
use crate::core::cash_return_state::converting::WaitFor;
use crate::core::cash_return_state::{Account, Change, Swap};
use crate::core::cash_route::{self, NoPair};
use crate::core::cash_route_cost::fee_in;
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::ask::Ask;
use crate::core::exec_book::{self, Book};
use crate::core::exec_book_flight;
use crate::core::free_cash;
use crate::core::reject_shape::shape;
use crate::core::types::{Asset, Cash, OwnPx, Side, TradeRequest, TradeResult, VenueId};
use crate::gateway::contract::{Venue, VenueKind};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::events::SpotPairState;
use crate::gateway::order_mark;
use crate::gateway::pending::PendingRef;
use crate::settings::read::At;
use crate::settings::venue_quotes;
use crate::storage::journal::Level;

use super::again::Old;
use super::qty::{self, Small};
use super::run::{Key, LOG, Local, call, client, edit, poll, read, same};
use super::settle;
use super::visible;
use super::wake::{Event, Ticket};

/// Почему ордера сейчас нет.
pub(super) enum Stop {
    /// Дальше менять нечего, а часть уже обменяна: обмен закончен; почему.
    Finish(&'static str),
    /// Ждём: что записать, какое событие разбудит, не дольше какого срока.
    Wait(Box<Swap>, Vec<Event>, Option<Duration>),
}

/// Пара обмена, снятая со справочника.
struct Pair {
    base: Asset,
    cash: Cash,
    buy: bool,
    rules: Box<SpotPairState>,
}

impl Pair {
    fn side(&self) -> Side {
        if self.buy { Side::Buy } else { Side::Sell }
    }
}

/// Готовый ордер.
struct Order {
    x: Arc<dyn Venue>,
    pair: Pair,
    req: TradeRequest,
    found: PendingRef,
    /// Сколько получаемой валюты ждём.
    expect: Decimal,
}

/// Одна попытка: ордер с разбором ответа или ожидание. Ошибок нет: следующий шаг записан в сделке.
pub(super) async fn attempt(core: &Core, key: &Key, c: &Change, local: &mut Local) {
    let s = &core.inner.swaps;
    let ticket = ticket(core, c);
    let ready = {
        let turn = s.turn(&c.at, &c.give);
        let _turn = turn.lock().await;
        match order(core, key, c, local).await {
            // Запись ID — под той же очередью: следующий обмен уже видит этот ордер и его деньги не возьмёт.
            Ok(o) => record(core, key, c, &o.x, (&o.req, &o.found), o.expect).await.map(|sent| (o, sent)),
            Err(stop) => Err(Some(stop)),
        }
    };
    if let Some(e) = local.heard.take() {
        denied(core, key, c, &e, local).await;
        priced(core, key, c, &e, local).await;
    }
    let stop = match ready {
        Ok((o, sent)) => place(core, key, o, &sent, local).await,
        Err(stop) => stop,
    };
    match stop {
        // Исход ордера может искать resolve.rs: ему нужна отметка до ордера.
        None => local.ticket = Some(ticket),
        Some(Stop::Finish(why)) => settle::finish(core, key, c, why).await,
        Some(stop) => rest(core, key, &ticket, stop).await,
    }
}

/// Отметка событий обмена — брать до проверки или вопроса к бирже. Ошибок нет.
pub(super) fn ticket(core: &Core, c: &Change) -> Ticket {
    core.inner.swaps.ticket(&[money(c), Event::Frame(c.at.clone()), Event::Pairs, Event::Secrets])
}

/// Причина — в запись, и ждём её события. Ошибок нет.
pub(super) async fn rest(core: &Core, key: &Key, ticket: &Ticket, stop: Stop) {
    let Stop::Wait(step, on, pause) = stop else { return };
    let mut pause = pause;
    if let Some(now) = read(core, key).filter(|x| client(&x.step).is_none()) {
        let why = step.words();
        set(core, key, &now, *step).await;
        // Денег нет: их мог забрать прежний ордер, о котором человек сказал «не было».
        if on.iter().any(|e| matches!(e, Event::Money(..))) {
            match super::again::stopped(core, key, &now, &why).await {
                Old::Back => return,
                Old::Absent => {}
                Old::Unsure(again) => pause = pause.into_iter().chain(again).min(),
            }
        }
    }
    core.inner.swaps.until(ticket, &on, pause).await;
}

/// Та ли это причина. Числа в тексте не в счёт (reject_shape.rs): «пауза … ещё N мс» каждый раз новая, и база писалась бы на каждый опрос. Ошибок нет.
fn alike(a: &Swap, b: &Swap) -> bool {
    match (a, b) {
        (Swap::Ready { why: Some(a) }, Swap::Ready { why: Some(b) }) => shape(a) == shape(b),
        (Swap::Human { why: a, maybe_sent: x }, Swap::Human { why: b, maybe_sent: y }) => x == y && shape(a) == shape(b),
        (Swap::Refused { why: a, wait: x }, Swap::Refused { why: b, wait: y }) => x == y && shape(a) == shape(b),
        _ => a == b,
    }
}

/// Новый шаг — в запись; тот же самый базу не трогает. Без человека не решится — ещё и уведомление. Ошибок нет.
pub(super) async fn set(core: &Core, key: &Key, was: &Change, step: Swap) {
    if alike(&was.step, &step) {
        return;
    }
    let ask = match &step {
        Swap::Human { why, .. } if on_wallet(core, &was.at) => Some((why.clone(), "деньги остаются на кошельке как есть; бот проверит снова, когда обновится справочник бирж")),
        Swap::Human { why, .. } => Some((why.clone(), "бот продолжит, когда пара появится")),
        Swap::Refused { why, wait: WaitFor::Secrets } => Some((why.clone(), "бот повторит, когда ключ сменят")),
        Swap::Refused { .. } | Swap::Ready { .. } | Swap::Sent { .. } => None,
    };
    if edit(core, key, was, |_, c| c.step = step).await.is_some()
        && let Some((why, next)) = ask
    {
        call(core, key, was, &why, next).await;
    }
}

/// Обмен идёт кошельком DEX. Ошибок нет.
pub(super) fn on_wallet(core: &Core, v: &VenueId) -> bool {
    crate::core::trade_ops::kind(core, v) == Ok(VenueKind::Dex)
}

/// Деньги, которые меняем.
fn money(c: &Change) -> Event {
    Event::Money(c.at.clone(), c.give.clone())
}

/// Ожидание денег. Биржа присылает изменения баланса — будит событие; не присылает — остаток смотрим снова через паузу опроса.
pub(super) fn poor(core: &Core, c: &Change, step: Swap) -> Stop {
    let at = At { venue: Some(&c.at.0), coin: None };
    let on = core.inner.deps.settings.flag("venue.balance_events", at).unwrap_or(false);
    let silent = core.inner.deps.gw.now(&c.at).is_none_or(|x| x.silent_balance());
    wait(step, money(c), if on && !silent { None } else { poll(core, &c.at) })
}

/// Пауза биржи после лимита запросов; не задана — пауза опроса. Ошибок нет.
fn limit(core: &Core, c: &Change) -> Option<Duration> {
    let at = At { venue: Some(&c.at.0), coin: None };
    let pause = core.inner.deps.settings.integer("venue.rate_limit_pause_ms", at).map(Duration::from_millis);
    pause.ok().or_else(|| poll(core, &c.at))
}

/// Ожидание с причиной `why`: повтор через паузу опроса — события у такого сбоя нет.
pub(super) fn later(core: &Core, c: &Change, why: impl Into<String>) -> Stop {
    Stop::Wait(Box::new(Swap::Ready { why: Some(why.into()) }), vec![Event::Pairs, Event::Secrets], poll(core, &c.at))
}

/// Ожидание события `on`; справочник пар и ключи будят всегда.
fn wait(step: Swap, on: Event, pause: Option<Duration>) -> Stop {
    Stop::Wait(Box::new(step), vec![on, Event::Pairs, Event::Secrets], pause)
}

/// Ожидание кадра пары; поток молчит — смотрим снова через паузу опроса: стакан тогда берётся по REST.
fn frame(core: &Core, c: &Change, step: Swap) -> Stop {
    wait(step, Event::Frame(c.at.clone()), poll(core, &c.at))
}

/// Пара обмена сейчас. Ошибки: чего ждать.
fn pair(core: &Core, c: &Change) -> Result<Pair, Stop> {
    let at = At { venue: Some(&c.at.0), coin: None };
    let main = venue_quotes::base(&core.inner.deps.settings, at).map_err(|e| later(core, c, e.message))?;
    let m = crate::market_rd!(core.inner.market);
    let step = match cash_route::traded(&m, &c.at, &main, (&c.give, &c.take)) {
        Ok(p) => {
            let base = Asset { ticker: p.base.to_string(), chain: None, contract: None };
            return Ok(Pair { base, cash: p.cash, buy: p.buy, rules: Box::new(p.rules.clone()) });
        }
        Err(NoPair::Unread) => Swap::Ready { why: Some("справочник пар биржи ещё не прочитан".into()) },
        Err(NoPair::Gone) => Swap::Human { why: format!("пары {}/{} у биржи нет", c.give, c.take), maybe_sent: false },
        Err(NoPair::Closed(why)) => Swap::Refused { why, wait: WaitFor::Pair },
    };
    Err(wait(step, Event::Pairs, None))
}

/// Стакан пары для ордера: новее прошлого ответа биржи и с другой ценой, чем та, которую она отвергла. Возвращает: стакан, лучшую цену. Ошибки: чего ждать.
async fn book(core: &Core, c: &Change, p: &Pair, local: &mut Local) -> Result<(Book, OwnPx), Stop> {
    let b = exec_book::book_on(core, &c.at, p.base.clone(), &p.cash, p.side()).await;
    let b = b.map_err(|e| frame(core, c, Swap::Ready { why: Some(e.message) }))?;
    let empty = || frame(core, c, Swap::Ready { why: Some("стакан пары обмена пуст".into()) });
    let best = b.snap.own().and_then(|x| x.best(p.side())).ok_or_else(empty)?;
    shut(core, c, local, best)?;
    if !old(&b, local) {
        return Ok((b, best));
    }
    // Нового кадра у тихой пары может не быть долго: спрашиваем стакан у биржи сразу, а потом — не чаще паузы опроса.
    if local.asked_at.is_some_and(|t| poll(core, &c.at).is_none_or(|pause| t.elapsed() < pause)) {
        return Err(frame(core, c, Swap::Ready { why: None }));
    }
    local.asked_at = Some(Instant::now());
    let b = asked(core, c, p).await?;
    if old(&b, local) {
        return Err(frame(core, c, Swap::Ready { why: None }));
    }
    let best = b.snap.own().and_then(|x| x.best(p.side())).ok_or_else(empty)?;
    shut(core, c, local, best)?;
    Ok((b, best))
}

/// Снят ли стакан до прошлого ответа биржи. Время — кадра, а не снимка: снимок потока адаптер делает в момент вопроса, даже если кадр старый. Ошибок нет.
fn old(b: &Book, local: &Local) -> bool {
    local.after.is_some_and(|t| b.snap.own().is_none_or(|x| x.at() <= t))
}

/// Закрыта ли лучшая цена (Local.shut). Ошибки: ждём другую — без срока или до его конца.
fn shut(core: &Core, c: &Change, local: &Local, best: OwnPx) -> Result<(), Stop> {
    let Some(left) = local.closed(best) else { return Ok(()) };
    Err(wait(c.step.clone(), Event::Frame(c.at.clone()), left.or_else(|| poll(core, &c.at))))
}

/// Стакан пары запросом к бирже. Ошибки: чего ждать.
async fn asked(core: &Core, c: &Change, p: &Pair) -> Result<Book, Stop> {
    let x = core.inner.deps.gw.get(&c.at).await.map_err(|e| later(core, c, e.message))?;
    let on = Ask::of_coin(x.as_ref(), p.base.clone(), &p.cash, None);
    let (view, _) = exec_book_flight::rest_attempt(&on, p.side(), on.rest_ready(), false).await;
    view.map(|snap| Book { snap, rest: true }).map_err(|e| frame(core, c, Swap::Ready { why: Some(e.message) }))
}

/// Почему нет объёма: мало денег или глубины, либо площадка не ответила.
enum NoLot {
    Small(Small),
    Stop(Stop),
}

/// Объём на `sum` по стакану. Ставка комиссии в отдаваемой валюте — из котировки площадки. Ошибки: NoLot.
async fn lot(core: &Core, c: &Change, p: &Pair, b: &Book, sum: Decimal) -> Result<qty::Lot, NoLot> {
    let fit = |rate: Decimal| {
        let own = b.snap.own().ok_or_else(|| NoLot::Stop(later(core, c, "стакана пары обмена нет")))?;
        qty::fit(own, p.buy, sum, rate, &p.rules).map_err(NoLot::Small)
    };
    let plain = fit(Decimal::ZERO)?;
    let q = b.snap.price_own(plain.qty).await.map_err(|e| NoLot::Stop(later(core, c, e.message)))?;
    let paid = if p.buy { q.fillable_qty * q.avg_price } else { q.fillable_qty };
    fit(fee_in(&q, &c.give).checked_div(paid).unwrap_or_default())
}

/// Всё до записи ID. Ошибки: чего ждать.
async fn order(core: &Core, key: &Key, c: &Change, local: &mut Local) -> Result<Order, Stop> {
    let p = pair(core, c)?;
    let x = core.inner.deps.gw.get(&c.at).await.map_err(|e| later(core, c, e.message))?;
    let thin = || frame(core, c, Swap::Ready { why: Some("в стакане пары обмена мало глубины".into()) });
    // Сначала — хватает ли на ордер самой суммы: не хватает — биржу об остатке не спрашиваем.
    let (b, best) = book(core, c, &p, local).await?;
    match lot(core, c, &p, &b, c.left()).await {
        Ok(_) => {}
        Err(NoLot::Stop(stop)) => return Err(stop),
        Err(NoLot::Small(Small::Depth)) => return Err(thin()),
        Err(NoLot::Small(Small::Money)) if !c.given.is_zero() => return Err(Stop::Finish("остаток меньше ордера биржи и лежит на ней")),
        Err(NoLot::Small(Small::Money)) => {
            let why = format!("{} {} меньше минимума ордера", c.left().normalize(), c.give);
            return Err(wait(Swap::Refused { why, wait: WaitFor::Rules }, Event::Pairs, None));
        }
    }
    let free = match x.balance(&c.give).await {
        Ok(row) => row.map_or(Decimal::ZERO, |b| b.free),
        Err(e) => {
            let stop = later(core, c, format!("балансы: {}", e.message));
            local.heard = Some(e);
            return Err(stop);
        }
    };
    free_cash::note(core, &c.at, &c.give, free);
    let seen = visible::of(core, &key.deal, c, None, free);
    let short = format!("на торговом счёте свободно {} {} из {}", seen.normalize(), c.give, c.left().normalize());
    // Меньше, чем меняем: разницу мог забрать прежний ордер, о котором человек сказал «не было». Сначала — он, потом ордер на то, что есть.
    if seen < c.left() {
        let wait = |pause| Stop::Wait(Box::new(Swap::Ready { why: Some(format!("{short}; прежний ордер проверяем ещё раз")) }), vec![Event::Pairs, Event::Secrets], pause);
        match super::again::stopped(core, key, c, &Swap::Ready { why: Some(short.clone()) }.words()).await {
            Old::Absent => {}
            Old::Back => return Err(wait(Some(Duration::ZERO))),
            Old::Unsure(pause) => return Err(wait(pause)),
        }
    }
    // Остаток читали у биржи — кадр потока берём заново: ордер идёт по самому свежему. Стакан, взятый запросом, — тот же.
    let (b, best) = if b.rest { (b, best) } else { book(core, c, &p, local).await? };
    let lot = match lot(core, c, &p, &b, c.left().min(seen)).await {
        Ok(lot) => lot,
        Err(NoLot::Stop(stop)) => return Err(stop),
        Err(NoLot::Small(Small::Depth)) => return Err(thin()),
        Err(NoLot::Small(Small::Money)) => {
            return Err(poor(core, c, Swap::Ready { why: Some(short) }));
        }
    };
    // Человек сказал «обмена не было», а повтор прежнего ID биржа отклонит сама: ID — прежний.
    if local.same_id.is_none() {
        local.same_id = super::hand::same_id(core, key, c);
    }
    let req = TradeRequest {
        venue: c.at.clone(),
        asset: p.base.clone(),
        side: p.side(),
        qty: lot.qty,
        worst_price: lot.px,
        deal_id: key.deal.clone(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: p.cash.clone(),
        client_id: local.same_id.clone(),
    };
    local.best = Some(best);
    let (req, found) = match x.prepare_order(req).await {
        Ok(ready) => ready,
        Err(e) => {
            let stop = refusal(core, c, &e).unwrap_or_else(|| later(core, c, e.message.clone()));
            local.heard = Some(e);
            return Err(stop);
        }
    };
    if req.client_id.is_none() {
        return Err(later(core, c, "биржа не дала ID ордера обмена"));
    }
    let expect = if p.buy { req.qty } else { req.qty * req.worst_price.get() };
    Ok(Order { x, pair: p, req, found, expect })
}

/// Записывает ордер в сделку и базу до отправки. Принимает: ядро, часть, прежний обмен, площадку, запрос и «чем найти», сколько ждём получить. Возвращает: обмен с этим ордером. Ошибки: Err(None) — шаг уже другой или такой ID занят: читать заново;
/// Err(Some) — база не приняла запись, ордера не будет.
pub(super) async fn record(
    core: &Core,
    key: &Key,
    was: &Change,
    x: &Arc<dyn Venue>,
    (req, found): (&TradeRequest, &PendingRef),
    expect: Decimal,
) -> Result<Change, Option<Stop>> {
    let id = req.client_id.clone().unwrap_or_default();
    let ids = crate::core::unsettled::ids(core);
    let taken = {
        let deals = lk(&core.inner.deals);
        let steps = ids.iter().filter_map(|x| deals.get(x)).flat_map(parts::all).filter_map(|p| p.swap());
        steps.into_iter().any(|c| client(&c.step) == Some(&id))
    };
    if taken {
        return Err(None);
    }
    let step = Swap::Sent {
        req: Box::new(req.clone()),
        pending: Box::new(found.clone()),
        order_id: None,
        expect,
        at: Utc::now(),
        window_ms: x.order_proof().map(|p| p.window_ms),
        account: x.swap_account().ok().map(|print| Account::of(&print, &id)),
        ask: None,
    };
    let sent = Change { n: was.n + 1, step: step.clone(), ..was.clone() };
    // Ордер с прежним ID — для биржи тот же самый: искать прежний отдельно больше нечего, его итог придёт сюда.
    let twin = super::hand::prior(core, key, was).filter(|x| client(&x.sent) == Some(&id));
    let write = |d: &mut Deal, c: &mut Change| {
        (c.n, c.step) = (was.n + 1, step);
        if let Some(cash) = d.cash.as_mut() {
            cash.priors.retain(|x| Some(x) != twin.as_ref());
        }
    };
    match edit(core, key, was, write).await {
        None => Err(None),
        Some(None) => Ok(sent),
        Some(Some(e)) => {
            let why = format!("ID ордера не записан в базу: {e}");
            let undo = |d: &mut Deal, c: &mut Change| {
                c.step = Swap::Ready { why: Some(why.clone()) };
                if let Some(cash) = d.cash.as_mut() {
                    cash.priors.extend(twin);
                }
            };
            edit(core, key, &sent, undo).await;
            idle(core, was);
            Err(Some(later(core, was, why)))
        }
    }
}

/// Кому биржа скажет номер ордера: запись номера — своей задачей, её сбой итога ордера не меняет. `told` — номер назван.
fn teller(core: &Core, key: &Key, sent: &Change, told: &Arc<OnceLock<()>>) -> order_mark::Tell {
    let (core, key, sent, told) = (core.clone(), key.clone(), sent.clone(), told.clone());
    Arc::new(move |id: &str| {
        if told.set(()).is_ok()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let (core, key, sent, id) = (core.clone(), key.clone(), sent.clone(), id.to_string());
            rt.spawn(async move { named(&core, &key, &sent, &id).await });
        }
    })
}

/// Отправка и разбор ответа. Возвращает: чего ждать; None — итог записан или ордер надо искать. Ошибок нет.
async fn place(core: &Core, key: &Key, o: Order, sent: &Change, local: &mut Local) -> Option<Stop> {
    let repeated = local.same_id.take().is_some();
    let told = Arc::new(OnceLock::new());
    let tell = teller(core, key, sent, &told);
    let answer = order_mark::scope(tell, o.x.trade(o.req.clone())).await;
    // Ордер мог съесть уровни снимка — следующему нужен новый.
    exec_book::forget(core, &sent.at, &o.pair.base, &o.pair.cash, o.pair.side());
    local.answered();
    let e = match answer {
        Ok(r) => {
            local.denied = 0;
            return settled(core, key, sent, &r, local).await;
        }
        Err(e) => e,
    };
    denied(core, key, sent, &e, local).await;
    let text = format!("Сделка {}: ордер обмена {} на {} — {}", key.deal, o.req.client_id.as_deref().unwrap_or_default(), sent.at.0, e.message);
    core.inner.deps.log(Level::Warn, LOG, Some(&sent.at.0), text, None).await;
    let stop = match refusal(core, sent, &e) {
        // Не отправлялся: правила могли смениться после записи — новый ордер их уже учтёт.
        stop if e.unsent => stop.filter(|_| e.code != ErrorCode::OrderRejected).or_else(|| Some(later(core, sent, e.message.clone()))),
        // Номер назван или ID прежний: отказ не доказывает, что ордера нет.
        stop => stop.filter(|_| told.get().is_none() && !repeated),
    };
    let Some(Stop::Wait(step, on, pause)) = stop else {
        if let Some(id) = e.pending.as_ref().and_then(|p| p.venue_ref.as_deref()) {
            named(core, key, sent, id).await;
        }
        return None;
    };
    freed(core, key, sent, &e, Swap::clone(&step), local).await;
    Some(Stop::Wait(step, on, pause))
}

/// HTTP 403 (на ордер — без кода биржи: own_id.rs ведёт его как лимит): может пройти сам, а может быть и запрет ключу или IP. Второй подряд, на ордер или на чтение
/// остатка, — человеку, один раз. Биржа не отвечала (своя пауза адаптера, связь) — счёт тот же. Ошибок нет.
async fn denied(core: &Core, key: &Key, sent: &Change, e: &GatewayError, local: &mut Local) {
    if e.unsent || e.raw.is_none() {
        return;
    }
    // На чтение остатка Kraken и XT отдают его как BadResponse; число ответа — в тексте у всех.
    local.denied = if matches!(e.code, ErrorCode::RateLimited | ErrorCode::InsufficientPermissions | ErrorCode::BadResponse) && e.message.contains("HTTP 403") { local.denied + 1 } else { 0 };
    if local.denied == 2 {
        call(core, key, sent, &e.message, "проверьте ключ и доступ с IP сервера; бот повторяет после паузы биржи").await;
    }
}

/// Отказ по цене — биржи или её правил до отправки: лучшая цена закрыта на паузу биржи, дольше нельзя — коридор двигается и при стоящей цене. Второй подряд —
/// человеку, один раз. Ошибок нет.
async fn priced(core: &Core, key: &Key, c: &Change, e: &GatewayError, local: &mut Local) {
    if e.code != ErrorCode::PriceOutOfRange {
        return;
    }
    let until = limit(core, c).map(|p| Instant::now() + p);
    local.best.into_iter().for_each(|px| local.close(px, until));
    local.off += 1;
    if local.off == 2 {
        call(core, key, c, &e.message, "бот пробует снова: при другой цене или после паузы биржи").await;
    }
}

/// Ордера больше нет, денег он не тронул: шаг — с причиной, стоящие за ним обмены смотрят остаток снова. Кроме отказа «мало денег»: им их тоже не хватит, и двое будили
/// бы друг друга без паузы. Ошибок нет.
async fn freed(core: &Core, key: &Key, sent: &Change, e: &GatewayError, step: Swap, local: &mut Local) {
    priced(core, key, sent, e, local).await;
    set(core, key, sent, step).await;
    if e.code != ErrorCode::InsufficientBalance {
        idle(core, sent);
    }
}

/// Отправленного ордера больше нет, а деньги его на месте: пока он шёл, их вычитали все обмены этой валюты. Ошибок нет.
pub(super) fn idle(core: &Core, c: &Change) {
    core.inner.swaps.money(&c.at, &c.give);
}

/// Ордер исполнен — итог в сделку. Возвращает: чего ждать, если ордера исполняют ноль раз за разом. Ошибок нет.
pub(super) async fn settled(core: &Core, key: &Key, sent: &Change, r: &TradeResult, local: &mut Local) -> Option<Stop> {
    settle::apply(core, key, sent, r).await;
    local.answered();
    local.off = 0;
    if !r.filled_qty.is_zero() {
        local.filled();
        return None;
    }
    idle(core, sent);
    let best = local.best?;
    // Первый ноль — следующий кадр. Со второго подряд, при любой цене, — не чаще ордера на цену за паузу биржи: иначе ордера на каждый кадр упрутся в её лимит, и
    // встанут её обычные сделки.
    let before = local.zero_at.replace(best)?;
    let pause = limit(core, sent);
    for px in [before, best] {
        local.close(px, pause.map(|p| Instant::now() + p));
    }
    let why = format!("биржа снимает ордера без исполнения при цене {best}");
    if !std::mem::replace(&mut local.told, true) {
        call(core, key, sent, &why, "бот пробует снова: при другой цене или после паузы биржи").await;
    }
    Some(wait(Swap::Ready { why: Some(why) }, Event::Frame(sent.at.clone()), pause))
}

/// Номер ордера биржи — в запись. Уже есть или шаг другой — ничего. Ошибок нет.
pub(super) async fn named(core: &Core, key: &Key, sent: &Change, id: &str) {
    let new = |c: &Change| same(c, sent) && matches!(&c.step, Swap::Sent { order_id: None, .. });
    if read(core, key).is_some_and(|c| new(&c)) {
        edit(core, key, sent, |_, c| {
            if let Swap::Sent { order_id, .. } = &mut c.step {
                order_id.get_or_insert_with(|| id.to_string());
            }
        })
        .await;
    }
}

/// Чего ждать после отказа биржи этим кодом. None — код не отказ ордера: исход неизвестен. Ошибок нет.
fn refusal(core: &Core, c: &Change, e: &GatewayError) -> Option<Stop> {
    let step = |wait: WaitFor| Swap::Refused { why: e.message.clone(), wait };
    match e.code {
        ErrorCode::InsufficientBalance => Some(poor(core, c, step(WaitFor::Money))),
        ErrorCode::PriceOutOfRange => Some(frame(core, c, step(WaitFor::Frame))),
        ErrorCode::OrderRejected => Some(wait(step(WaitFor::Rules), Event::Pairs, None)),
        ErrorCode::RateLimited => Some(Stop::Wait(Box::new(step(WaitFor::Limit)), vec![Event::Secrets], limit(core, c))),
        ErrorCode::InvalidCredentials | ErrorCode::InsufficientPermissions | ErrorCode::IpNotAllowed | ErrorCode::SecretsLocked => {
            Some(Stop::Wait(Box::new(step(WaitFor::Secrets)), vec![Event::Secrets], None))
        }
        _ => None,
    }
}

/// Найденный ордер биржа отклонила — он точно не исполнился: шаг снова свободен. Возвращает: чего ждать — то же, что после отказа в ответ на ордер. Ошибок нет.
pub(super) async fn rejected(core: &Core, key: &Key, sent: &Change, e: &GatewayError, local: &mut Local) -> Stop {
    let stop = refusal(core, sent, e).unwrap_or_else(|| later(core, sent, e.message.clone()));
    if let Stop::Wait(step, ..) = &stop {
        freed(core, key, sent, e, Swap::clone(step), local).await;
    }
    stop
}
