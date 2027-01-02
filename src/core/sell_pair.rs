//! Файл: core/sell_pair.rs
//! Что делает: решение 770, П7.2, часть 6 (Д11, Д12, О19) — монета лежит на бирже, где она торгуется в нескольких валютах: продать в своей паре сделки или в другой.
//! - Своя пара котируется как всегда. Другие — только из памяти: кадр стакана адаптера, не старше venue.book_stale_ms и новее последней нашей продажи в этой паре. Ни запроса, ни ожидания, ни
//!   повтора (слова владельца — docs/DECISIONS.md, решение 770): не готово сразу — пары нет, продаём в своей.
//! - Сравнивают то, что останется после пути домой (cash_return_way.rs more_quiet, тоже из памяти): путь — то, что эта продажа добавит к прежней выручке сделки в той же валюте. Пути другой пары не
//!   посчитать — её нет; пути своей не посчитать — сравнить не с чем, берём свою. Равны — своя.
//! - Наружу выручка другой пары отдаётся за вычетом РАЗНИЦЫ путей: порог своей меряют до пути домой, и другую он мерит так же. Сколько из неё ещё вычтет «здесь» в выборе перегона (relay_target.rs Paid),
//!   записано в самой котировке — второй раз путь не считают. У отдельной сделки группы возврат вычтет own_return (sell_turn_fresh.rs settled), здесь — нет.
//! - Своя не котируется. Временно (стакан устарел, лимит, срок, связь) — ответ прежний. Дело в самой паре (биржа её сняла или закрыла продажу, глубины на всё нет, K нет) — другая, если она вмещает
//!   всё; порог ей считает тот, кто продаёт. Кто умеет продать часть («Перегон», «Продать и перегнать» — relay_part.rs with_parts) и предела части ещё не поставил, сверяет с дроблением: часть в своей и
//!   остаток в другой дают больше — ответ прежний, часть продаст relay_part.rs, остальное — следующим кругом. Не вмещает никто — так же.
//! - Своя ордера не примет (закрыта, количество меньше её минимума), а кадр другой старше нашей продажи в ней — ждём нового кадра, как после продажи в своей (without_own). Своя ордер берёт — ожидания нет.
//! - Количество — кратное шагу другой пары; ордер меньше её минимума или больше предела — пары нет. Идущие продажи той же монеты из стакана не вычитаются ни у своей, ни у другой: их разводит очередь
//!   продаж счёта (sell_turn.rs).
//! - Ордер уходит в пару котировки: её помнит sell_for.rs (take, head_for), пока ордер не кончился (ended). Память — в процессе: после перезапуска — своя пара.
//! - Биржа отклонила ордер в другой паре (sell_for.rs deny) — в этой сделке её больше нет до нажатия кнопки, и продажа сразу идёт снова, без неё (sell.rs). Сбой, лимит запросов и неизвестный исход — не
//!   отказ. Запасной рыночный ордер (решение 268) — только в своей паре.
//!
//! Пара одна, снимка валют нет, это DEX или стоит замок (cash_route.rs LOCKED) — другие пары не читаются вовсе: путь прежний.
//! Кто вызывает: trade_ops.rs (deal_quote), sell.rs (refused), sell_split.rs (even, share), relay_part.rs (seconds, second, frame, even), partial.rs
//! (better), dust.rs (takes), relay_part.rs (mark). От чего зависит: ask.rs, trade_ops.rs, cash_return_way.rs, manual_price.rs,
//! registry.rs, sale_marks.rs, stuck_lag.rs (Ticks). Настройки: venue.book_stale_ms — через адаптер; feed.stale_after_ms — срок ожидания (sell_turn_fresh.rs stale_ms).

use std::future::Future;
use std::time::Duration;

use futures_util::FutureExt;
use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::core::types::{Cash, Quote, RawQuote, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::ErrorCode;
use crate::gateway::{patience, quote_stage};

use super::deal::Deal;
use super::engine::{Core, lk, rd};
use super::op_error::OpError;
use super::sell_for::{Ask, Got, Miss};
use super::sell_loop::Job;
use super::stuck_lag::Ticks;

/// Ответ, который готов сразу. None — его пришлось бы ждать: работа брошена. Ошибок нет.
fn ready<T>(work: impl Future<Output = T>) -> Option<T> {
    tokio::task::unconstrained(Box::pin(work)).now_or_never()
}

/// Котировка продажи сделки на бирже: в своей паре `own` или в другой. Ответ — коробкой с типом dyn, как у deal_quote. Ошибки: как у котировки своей пары.
pub fn quote<'a>(core: &'a Core, deal: &'a Deal, own: Cash, locked: bool) -> Ask<'a> {
    // Коробка — здесь: место под котировку не лежит в кадре того, кто ждёт (trade_ops.rs deal_quote).
    let first = Box::pin(super::trade_ops::quote_in(core, deal, own.clone()));
    let all = seconds(core, deal, &own, locked);
    if all.is_empty() {
        if deal.cash.is_some() {
            super::relay_part::note(None);
        }
        return Box::pin(async move { first.await.map_err(|no| told(deal, no.e)) });
    }
    Box::pin(async move {
        let got = match first.await {
            Ok(got) if !shut(core, deal, &own) && fits(core, deal, &got) => Ok(chosen(core, deal, &own, got, all)),
            Ok(got) => Box::pin(without_own(core, deal, &own, all, Ok(got))).await,
            Err(no) if shut(core, deal, &own) => Box::pin(without_own(core, deal, &own, all, Err(no.e))).await,
            Err(no) => other(core, deal, &own, no, all),
        }
        .map_err(|e| told(deal, e));
        super::relay_part::note(got.as_ref().ok().and_then(|x| x.1.raw.as_ref()?.home));
        got
    })
}

/// Ошибка своей пары вместе с прежним отказом другой. Ошибок нет.
fn told(deal: &Deal, mut e: OpError) -> OpError {
    super::sell_for::earlier(deal, &mut e);
    e
}

/// Своя пара ордера не примет: закрыта или количество меньше её минимума, — берём другую. Годной нет, потому что её кадр ещё не показал нашу же продажу в ней, — ждём нового, как своя пара ждёт своего
/// (sell_turn_fresh.rs): те же тики монеты, тот же срок feed.stale_after_ms. Это единственное ожидание другой пары: своя берёт — его нет. `mine` — ответ своей: он остаётся, если ждать нечего. Ошибки:
/// его причина; кадр не пришёл — «стакан устарел».
async fn without_own(core: &Core, deal: &Deal, own: &Cash, all: Vec<Cash>, mine: Result<Got, OpError>) -> Result<Got, OpError> {
    // Подписка — до первого взгляда: тик, пришедший между ними, не теряется.
    let mut ticks = Ticks::new(core);
    let until = Instant::now() + Duration::from_millis(super::sell_turn_fresh::stale_ms(core, &deal.at).unwrap_or(0));
    loop {
        if let Some(got) = instead(core, deal, own, all.clone()) {
            return Ok(got);
        }
        if !all.iter().any(|cash| unseen(core, deal, cash)) {
            return mine;
        }
        if !ticks.next(core, deal, Some(until)).await {
            let text = format!("{}: своя пара монеты этого ордера не примет, а стакан другой ещё не показал нашу прошлую продажу в ней", deal.at.0);
            return Err(OpError { code: Some(ErrorCode::StaleData), ..OpError::from(text) });
        }
    }
}

/// Продавали ли в этой паре так недавно, что её кадра новее ещё нет. Ошибок нет.
fn unseen(core: &Core, deal: &Deal, cash: &Cash) -> bool {
    super::sale_marks::ended(core, &deal.at, deal.held_asset(), cash).is_some() && frame(core, deal, cash).is_none()
}

/// Своя пара открыта, но не котируется. Ошибки: её причина — временная или другой пары на всё нет.
fn other(core: &Core, deal: &Deal, own: &Cash, no: Miss, all: Vec<Cash>) -> Result<Got, OpError> {
    if !no.no_way {
        return Err(no.e);
    }
    let Some((left, got)) = best(core, deal, own, all) else { return Err(no.e) };
    // Предел части уже стоит — её и продаём; части спрашивающий не продаёт — берём целиком.
    let splits = super::relay_part::parts() && !super::relay_part::capped(deal);
    let parts = if splits { split(core, deal, own, &got) } else { None };
    if parts.is_some_and(|parts| parts > left) { Err(no.e) } else { Ok(got) }
}

/// Котировка `got` своей пары или другая, где останется больше. Пары одной сделки нет, стоит замок — `got` как есть. Ошибок нет.
pub fn better(core: &Core, deal: &Deal, own: &Cash, got: Got, locked: bool) -> Got {
    let all = seconds(core, deal, own, locked);
    match all.is_empty() {
        true => got,
        // Меньше минимума своей: её ордер биржа не примет.
        false if !fits(core, deal, &got) => instead(core, deal, own, all).unwrap_or(got),
        false => chosen(core, deal, own, got, all),
    }
}

/// Своя пара ордер берёт: она или другая, где останется больше. Ошибок нет.
fn chosen(core: &Core, deal: &Deal, own: &Cash, got: Got, all: Vec<Cash>) -> Got {
    // Пути своей не посчитать — сравнить не с чем: своя.
    let Some(here) = way(core, deal, &got.1) else { return got };
    match best(core, deal, own, all) {
        Some((left, x)) if left > got.0 - here => x,
        _ => got,
    }
}

/// Не меньше ли ордер по этой котировке минимумов её пары, по худшей его цене. Правил пары нет — не известно, да. Ошибок нет.
fn fits(core: &Core, deal: &Deal, (_, q, book): &Got) -> bool {
    let Some(p) = rules(core, deal, &super::sell_for::pair(deal, q)) else { return true };
    let qty = super::costs_quote::floor_step(super::relay_part::qty(deal), Some(&p));
    let worst = book.as_ref().and_then(|b| super::worst::worst_of(&deal.at, b, Side::Sell, qty).ok());
    !super::dust::below_order(&p, qty, worst.map_or(q.own_price().get(), |w| w.price.get()))
}

/// Лучшая из других пар, когда своей нет. None — ни одна не годится. Ошибок нет.
fn instead(core: &Core, deal: &Deal, own: &Cash, all: Vec<Cash>) -> Option<Got> {
    best(core, deal, own, all).map(|x| x.1)
}

/// Лучшая из пар `all`: сколько останется после пути домой и котировка с выручкой за вычетом разницы путей (шапка). Ошибок нет.
fn best(core: &Core, deal: &Deal, own: &Cash, all: Vec<Cash>) -> Option<(Decimal, Got)> {
    let mut best: Option<(Decimal, Got)> = None;
    for cash in all {
        let Some((net, q, book)) = second(core, deal, &cash) else { continue };
        let Some(home) = way(core, deal, &q) else { continue };
        let left = net - home;
        if best.as_ref().is_none_or(|x| left > x.0) {
            let Some((net, q)) = even(core, deal, own, q, net) else { continue };
            best = Some((left, (net, q, book)));
        }
    }
    best
}

/// Другие валюты, за которые биржа сейчас покупает монету сделки. Пусто — их нет, снимка валют у сделки нет, это DEX, стоит замок. Ошибок нет.
pub fn seconds(core: &Core, deal: &Deal, own: &Cash, locked: bool) -> Vec<Cash> {
    if locked || deal.cash.is_none() || super::trade_ops::kind(core, &deal.at) != Ok(VenueKind::Cex) {
        return vec![];
    }
    let coins = rd(&core.inner.coins);
    let Some(p) = super::ticker_index::find(core, &coins, deal.held_asset()).and_then(|e| e.at(&deal.at)) else { return vec![] };
    let all = std::iter::once(Cash::Base).chain(p.more.iter().map(|x| x.cash.clone()));
    all.filter(|c| p.sells(c) && !super::sell_for::one_pair(deal, c, own) && !deal.sale_for.denied(&deal.at, c)).collect()
}

/// Ордер не прошёл. Биржа отклонила его в другой паре `other` (sell_for.rs ended, deny) — продажа заново, уже без неё: кнопка кнопкой, часть «Продать и перегнать» новой оценкой площадок, остальное режимом
/// застрявшей монеты; повторы не тратятся — пар конечное число. Иначе None, дальше прежний путь; биржа раньше отклоняла другую — ошибка называет и ту причину. Принимает: ядро, сделку, другую пару
/// ордера, его котировку, отказ, худшую цену, причину продажи и часть ли это кнопки. Сделку копирует здесь: в кадре продажи (sell.rs) места под неё не прибавляется. Ошибок нет.
#[inline(never)]
pub fn refused(core: &Core, deal: &mut Deal, other: Option<(VenueId, Cash)>, q: &Quote, e: &mut OpError, worst: Option<Decimal>, (why, part): (&str, bool)) -> Option<Job> {
    if let Some(pair) = other
        && super::sell_for::deny(deal, pair, e)
    {
        return Some(without(core, deal.clone(), e, why, part));
    }
    super::sell_for::refused(deal, q, e, worst);
    super::sell_for::earlier(deal, e);
    None
}

/// Продажа заново после отказа в другой паре. Ошибок нет.
fn without(core: &Core, mut deal: Deal, e: &OpError, why: &str, part: bool) -> Job {
    deal.note(format!("Биржа отклонила ордер в другой паре монеты: {e} — продаём без неё (решение 770)"));
    if !part && why != super::sell::BUTTON {
        return super::sell_next::stuck(core, deal, super::stuck_reason::StuckReason::Unsent(e.message.clone()), true);
    }
    let c = core.clone();
    // Запись сделки — у того, кто продаёт дальше.
    Box::pin(async move {
        if part { super::manual_relay::run(&c, deal).await } else { super::manual_sell::again(&c, deal).await }
    })
}

/// Стакан для повтора ордера внутри одной продажи (trade_ops.rs trade_as). None — ордер в своей паре, валюта одна или стоит замок: стакан берут как раньше. Ошибки: кадра другой пары в памяти нет —
/// «устарел»: ордер не ставится, продажа выберет пару заново.
pub fn again(core: &Core, id: &str, v: &VenueId, cash: &Cash, side: Side, locked: bool) -> Option<Result<super::exec_book::Book, OpError>> {
    if locked || side != Side::Sell {
        return None;
    }
    let deal = lk(&core.inner.deals).get(id).filter(|d| d.cash.is_some() && d.at == *v).cloned()?;
    let own = super::deal_cash::planned(&deal);
    if matches!(own, Cash::Token(_)) || super::sell_for::one_pair(&deal, cash, &own) {
        return None;
    }
    let text = || OpError { code: Some(ErrorCode::StaleData), ..OpError::from(format!("{}: свежего стакана другой пары монеты нет — ордер не повторяем", v.0)) };
    Some(frame(core, &deal, cash).map(|snap| super::exec_book::Book { snap, rest: false }).ok_or_else(text))
}

/// Возьмёт ли остаток `qty` своя пара сделки, если продали в другой, `cash`, и той он мал (dust.rs): своя открыта, ордер проходит её правила — по меньшей из двух цен, — и после пути домой что-то останется. Продали в своей или
/// своя закрыта — нет: остаток меряют по паре продажи, как у одной валюты. `price` — цена продажи в паре `cash`. Только память. Ошибок нет.
pub fn takes(core: &Core, deal: &Deal, cash: &Cash, qty: Decimal, price: Decimal) -> bool {
    let own = super::deal_cash::planned(deal);
    if super::sell_for::one_pair(deal, cash, &own) || shut(core, deal, &own) {
        return false;
    }
    let fits = || {
        let worth = |c: &Cash, sum: Decimal| super::deal_cash::value(deal, &deal.at, c, sum).ok();
        let mut price_here = worth(cash, price)?.checked_div(worth(&own, Decimal::ONE)?)?;
        // Другую взяли, потому что она дороже: есть кадр своей — меньшая из двух цен.
        if let Some(own_price) = frame(core, deal, &own).and_then(|x| x.own()?.deepest(Side::Sell, qty)) {
            price_here = price_here.min(own_price.get());
        }
        let sum = worth(&own, qty * price_here)?;
        Some(!super::dust::below_order(&rules(core, deal, &own)?, qty, price_here) && sum > as_own(core, deal, &own, sum)?)
    };
    fits() == Some(true)
}

/// Доля выручки, которая останется от цены стакана другой пары после комиссии `k` и пути домой сверх своего, — ею меряют границу части (sell_split.rs). Пара своя или пути не посчитать — `k`.
/// Ошибок нет.
pub fn share(core: &Core, deal: &Deal, q: &Quote, k: Decimal) -> Decimal {
    let own = super::deal_cash::planned(deal);
    let gross = q.fillable_qty * q.avg_price;
    let left = || {
        let net = gross * k;
        let more = way(core, deal, q)? - as_own(core, deal, &own, net).unwrap_or_default();
        (net - more).checked_div(gross)
    };
    if super::sell_for::one_pair(deal, &super::sell_for::pair(deal, q), &own) { k } else { left().filter(|k| *k > Decimal::ZERO).unwrap_or(k) }
}

/// Закрыта ли своя пара самой биржей: монета на бирже есть, а пары нет или продажа в ней закрыта. Ошибок нет: монеты в справочнике нет — не известно, нет.
fn shut(core: &Core, deal: &Deal, own: &Cash) -> bool {
    let coins = rd(&core.inner.coins);
    let at = super::ticker_index::find(core, &coins, deal.held_asset()).and_then(|e| e.at(&deal.at));
    at.is_some_and(|p| !p.sells(own))
}

/// Сколько останется, если продать в своей паре, что она вмещает, а остаток — в паре котировки `whole` (она вмещает всё), из тех же кадров. None — дробить нечего: своей глубины нет, часть или
/// остаток меньше минимума ордера, не посчитать. Ошибок нет.
fn split(core: &Core, deal: &Deal, own: &Cash, whole: &Got) -> Option<Decimal> {
    let snap = frame(core, deal, own)?;
    let qty = super::relay_part::qty(deal);
    let fill = super::deep_book_rows::coins(snap.own()?);
    let part = super::costs_quote::floor_step(fill, Some(&rules(core, deal, own)?));
    if part <= Decimal::ZERO || part >= qty {
        return None;
    }
    let raw = whole.2.as_ref()?.snap.raw();
    let left = |(net, q, _): Got| Some(net - way(core, deal, &q)?);
    Some(left(on(core, deal, own, snap, part)?)? + left(on(core, deal, &super::sell_for::pair(deal, &whole.1), raw, qty - part)?)?)
}

/// Котировка в другой паре на количество ордера — из памяти (шапка). None — кадра нет, он старый, глубины или K нет, ордер не по правилам пары, ответ не готов сразу. Ошибок нет.
pub(super) fn second(core: &Core, deal: &Deal, cash: &Cash) -> Option<Got> {
    on(core, deal, cash, frame(core, deal, cash)?, super::relay_part::qty(deal))
}

/// Котировка `qty` монет по кадру `snap` пары `cash`. None — как у second. Ошибок нет.
fn on(core: &Core, deal: &Deal, cash: &Cash, snap: super::ask::View, qty: Decimal) -> Option<Got> {
    let (v, a) = (&deal.at, deal.held_asset());
    let p = rules(core, deal, cash)?;
    // Шаг у пар разный: сверх него ордер не уйдёт, и выручки за это нет.
    let qty = super::costs_quote::floor_step(qty, Some(&p));
    if qty <= Decimal::ZERO {
        return None;
    }
    let unit = super::cash_rate::unit_of_deal(core, deal);
    let book = super::exec_book::Book { snap, rest: false };
    let work = super::trade_ops::sell_quote_unit(core, None, v, a, cash, qty, Some(&deal.id), Some(book), unit.as_ref());
    // Комиссию третьей монетой переводит живая цена — тоже только из памяти.
    let (_, (net, q, book)) = ready(quote_stage::memory_only(work))?.ok()?;
    // Пределы — по худшей цене: с ней ордер и уйдёт.
    let worst = super::worst::worst_of(v, book.as_ref()?, Side::Sell, qty).ok()?.price.get();
    super::costs_quote::order_limits(&v.0, Some(&p), qty, worst).ok()?;
    Some((net, q.by(unit.as_ref()), book))
}

/// Правила пары монеты сделки там, где монета лежит. Ошибок нет.
fn rules(core: &Core, deal: &Deal, cash: &Cash) -> Option<crate::gateway::events::SpotPairState> {
    let ticker = super::venue_ticker::ticker_on(core, deal.held_asset(), &deal.at);
    crate::market_rd!(core.inner.market).pair(&deal.at, &ticker, cash).cloned()
}

/// Кадр стакана другой пары из памяти адаптера — той же меры свежести, что у ордера. None — его нет. Ошибок нет.
pub(super) fn frame(core: &Core, deal: &Deal, cash: &Cash) -> Option<super::ask::View> {
    let (v, a) = (&deal.at, deal.held_asset());
    let gw = core.inner.deps.gw.now(v)?;
    let on = super::venue_ticker::on_venue(core, a, v);
    let ask = super::ask::Ask::of_coin(gw.as_ref(), on, cash, None);
    let snap = ready(patience::exec_scope(quote_stage::memory_only(ask.view(Side::Sell))))?.ok()?;
    // Кадр не новее нашей же продажи в этой паре её не показывает: ждать нового незачем, есть своя пара.
    let sold = super::sale_marks::ended(core, v, a, cash);
    let at = snap.own()?.at();
    sold.is_none_or(|end| at > end).then_some(snap)
}

/// Выручка `net` котировки `q` в мерках своей пары: за вычетом разницы путей домой; сколько из неё ещё вычтет тот, кто сравнивает со своей, — в котировке (RawQuote.home). Пути своей не посчитать —
/// вычтен весь путь этой, и больше ничего. Пара своя — как есть; отдельной сделке группы путь вычтет own_return, но посчитать его должно быть можно. None — пути не посчитать. Ошибок нет.
pub(super) fn even(core: &Core, deal: &Deal, own: &Cash, mut q: Quote, net: Decimal) -> Option<(Decimal, Quote)> {
    if super::sell_for::one_pair(deal, &super::sell_for::pair(deal, &q), own) {
        return Some((net, q));
    }
    if super::manual_price::needs_individual_return(core, deal) {
        ready(super::manual_price::own_return(core, deal, &q, q.qty, net))?.ok()?;
        return Some((net, q));
    }
    let home = way(core, deal, &q)?;
    let as_own = as_own(core, deal, own, net).unwrap_or_default();
    let unit = super::cash_rate::unit_of_deal(core, deal);
    // Валюта пары — сама валюта сети: перевода не было, и записи о нём тоже.
    let raw = q.raw.get_or_insert_with(|| {
        let cur = deal.cash.as_ref().map(|c| c.unit.clone()).unwrap_or_default();
        Box::new(RawQuote { cash: q.cash.clone(), avg_price: q.avg_price, cur, costs: q.costs.clone(), unit, why: None, home: None })
    });
    raw.home = Some(as_own);
    Some((net - home + as_own, q))
}

/// Путь домой той же выручки, будь она получена в своей паре. None — не посчитать. Ошибок нет.
fn as_own(core: &Core, deal: &Deal, own: &Cash, net: Decimal) -> Option<Decimal> {
    let cur = super::deal_cash::name(deal, &deal.at, own)?;
    let rate = super::deal_cash::value(deal, &deal.at, own, Decimal::ONE).ok()?;
    home_of(core, deal, &cur, net.checked_div(rate)?)
}

/// Сколько к пути домой добавит выручка по котировке `q`: прежняя в этой же валюте здесь едет тем же выводом. Возврата нет — 0. None — пути нет, его не посчитать или ответ не готов сразу. Ошибок нет.
fn way(core: &Core, deal: &Deal, q: &Quote) -> Option<Decimal> {
    let (cur, sum) = super::manual_price::sold_cash(core, deal, q, q.qty).ok()?;
    home_of(core, deal, &cur?, sum)
}

/// То же для суммы `sum` валюты `cur`. None — как у way. Ошибок нет.
fn home_of(core: &Core, deal: &Deal, cur: &str, sum: Decimal) -> Option<Decimal> {
    if !super::cash_return_deal::wanted(core, deal) {
        return Some(Decimal::ZERO);
    }
    ready(super::cash_return_way::more_quiet(core, deal, &deal.at, (cur, sum)))?
}
