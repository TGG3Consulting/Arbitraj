//! Файл: core/relay_target.rs
//! Что делает: решение 770, П7.2, часть 5 — за какую валюту перегнанную монету продадут на цели и сколько это даст:
//! - pairs — пары: на площадке покупки — валюта покупки, на площадке продажи — валюта продажи по плану, на третьей DEX — валюта сети, на третьей бирже — каждая открытая пара монеты. Пока стоит
//!   замок (cash_route.rs LOCKED), у третьей биржи — только основная: выручку в другой валюте пришлось бы менять, а обмены включает П7.5;
//! - price — каждая пара считается на сделке, какой она станет после перегона (deal_cash.rs sent): со своей площадкой, K и парой; пары — рядом, приход на цель спрашивают один раз. Берётся та, где
//!   больше чистыми; нет K, глубины, рынка — пары нет, причина в журнале; годной нет, а хоть одна не посчиталась — цель не оценена;
//! - Went — что записать в сделку, если цель выбрана: тот же снимок (deal_cash.rs went), а не посчитанный заново;
//! - reserve — запас на ход цены за дорогу: ряд той же пары;
//! - Back — путь домой выручки у обеих сторон, здесь и на цели (cash_return_way.rs home_from). Вся выручка едет прямо в валюте сети — его не спрашивают ни у кого, числа прежние; хоть одна
//!   не прямо — спрашивают у всех (цель, которую отклонит relay_currency.rs block, не в счёт: её всё равно не возьмут), вместе с комиссией вывода прямой: иначе она выиграла бы на ней. Порог убытка и пыль — по числам до пути: продажу здесь ими меряют так же. Путь цели не
//!   посчитать, его нет или он с обменом, а замок стоит, — не цель. Путь отсюда не посчитать — цель со своим путём против полной выручки здесь;
//! - returned — у отдельной сделки группы — за вычетом возврата её выручки, каждой валюты отдельно.
//!
//! Снимка валют нет и списков нет — пара одна, основная, и расчёт прежний, вопрос в вопрос.
//! Кто вызывает: relay.rs, manual_relay.rs, manual_price.rs (legs), manual_relay_targets.rs (sells). От чего зависит: relay_part_target.rs, relay_reserve.rs (params_in), relay_value.rs, deal_cash.rs, manual_price.rs, registry.rs.
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use rust_decimal::Decimal;
use tokio::sync::OnceCell;

use crate::core::types::{Asset, Cash, Cost, DexAccountId, Quote, Unit, VenueId};
use crate::storage::journal::Level;

use super::cash_return_way::Home;
use super::deal::Deal;
use super::engine::{Core, rd};
use super::registry::Presence;
use super::relay_value::Parts;
use super::settlement_unit::UnitRatio;

/// Приход на цель: монет там, затраты пути, единицы (relay_value.rs arrival).
pub type Arrived = Result<(Decimal, Vec<Cost>, UnitRatio), String>;

/// Продажа на цели за одну валюту.
#[derive(Clone, Default)]
pub struct Leg {
    pub cash: Cash,
    /// Сделка после перегона: её снимок валют. None — валюта одна.
    pub then: Option<Box<Deal>>,
    /// Её курсы. None — валюта одна.
    pub unit: Option<Unit>,
    /// Замок обменов снят: «здесь» на части — и в другой паре биржи.
    pub open: bool,
    /// Приход — один на все пары цели. None — пара одна: спрашивает каждый расчёт, как раньше.
    pub trip: Option<Arc<OnceCell<Arrived>>>,
}

impl Leg {
    /// Сделка, на которой считается эта пара. Ошибок нет.
    pub fn deal<'a>(&'a self, deal: &'a Deal) -> &'a Deal {
        self.then.as_deref().unwrap_or(deal)
    }

    /// Валюта сети. None — валюта одна. Ошибок нет.
    pub fn d(&self) -> Option<&str> {
        self.unit.as_ref().map(Unit::d)
    }

    /// Тикер валюты, за которую продадут на `to`. None — валюта одна. Ошибок нет.
    pub fn cur(&self, deal: &Deal, to: &VenueId) -> Option<String> {
        super::deal_cash::name(self.deal(deal), to, &self.cash)
    }

    /// Приход на цель. Ошибки: как у relay_value.rs arrival.
    pub(super) async fn arrival(&self, core: &Core, way: (&VenueId, &VenueId), a: &Asset, qty: Decimal) -> Arrived {
        self.arrival_by(core, way, a, qty, None).await
    }

    /// То же; `wallet` — кошелёк DEX, с которого монета поедет (None — кошелёк площадки). Ошибки: как там.
    pub(super) async fn arrival_by(&self, core: &Core, (from, to): (&VenueId, &VenueId), a: &Asset, qty: Decimal, wallet: Option<&DexAccountId>) -> Arrived {
        let ask = || super::relay_value::arrival(core, from, to, a, qty, wallet);
        match &self.trip {
            None => ask().await,
            Some(trip) => trip.get_or_init(ask).await.clone(),
        }
    }
}

/// За что заплатят здесь по котировке `q`: на бирже — пара сделки; у продажи на DEX за R плана — то, что назвала котировка: за R не вышло — валюта сети (sell_for.rs). None — у такой продажи
/// котировки перед глазами нет, и валюта не известна. Ошибок нет.
pub fn paid(deal: &Deal, q: Option<&Quote>) -> Option<Paid> {
    let home = q.and_then(|q| q.raw.as_ref()?.home);
    match super::deal_cash::planned(deal) {
        Cash::Token(_) => q.map(|q| Paid::from(super::sell_for::paid(q))),
        cash => Some(Paid { cash, home }),
    }
}

/// То же, когда от котировки осталось одно число: `home` — её метка (relay_part.rs marking). Ошибок нет.
pub fn paid_as(deal: &Deal, home: Option<Decimal>) -> Option<Paid> {
    Some(Paid { home, ..paid(deal, None)? })
}

/// То же у части, посчитанной в другой паре биржи. None — часть в своей. Ошибок нет.
pub(super) fn paid_part(deal: &Deal, p: &super::relay_part::Part) -> Option<Paid> {
    Some(Paid { cash: super::deal_cash::planned(deal), home: Some(p.home?) })
}

/// За что заплатят здесь. Выручка другой пары биржи приходит уже приведённой к своей (sell_pair.rs even): `cash` — своя, `home` — сколько из выручки осталось вычесть.
#[derive(Debug, Clone, PartialEq)]
pub struct Paid {
    pub cash: Cash,
    home: Option<Decimal>,
}

impl From<Cash> for Paid {
    fn from(cash: Cash) -> Self {
        Paid { cash, home: None }
    }
}

/// Спрашивают ли путь домой (шапка).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Back {
    asks: bool,
}

impl Back {
    /// Принимает: ядро, сделку, цели с монетой на них, за что заплатят здесь (paid). Возврата нет или его затраты уже в оценке (отдельная сделка группы) — не спрашивают. Только память. Ошибок нет.
    pub fn of<'a>(core: &Core, deal: &Deal, mut targets: impl Iterator<Item = (&'a VenueId, &'a Asset)>, here: Option<&Paid>) -> Back {
        if (deal.cash.is_none() && super::cash_rate::listed(core).is_none()) || !super::cash_return_deal::wanted(core, deal) || super::manual_price::needs_individual_return(core, deal) {
            return Back::default();
        }
        let own = here.map_or_else(|| super::deal_cash::planned(deal), |x| x.cash.clone());
        let plain = |d: &Deal, at: &VenueId, cash: &Cash| d.cash.is_none() || super::deal_cash::name(d, at, cash).is_some_and(|cur| super::cash_return_way::plain(d, at, &cur));
        // Здесь — на той же копии, что и в here: площадки, где лежит монета, в снимке могло не быть.
        let there = super::deal_cash::sent(core, deal, &deal.at, &own);
        let straight = |to: &VenueId, a: &Asset| legs(core, deal, to, a, super::cash_route::LOCKED).iter().all(|leg| plain(leg.deal(deal), to, &leg.cash));
        Back { asks: !plain(there.as_deref().unwrap_or(deal), &deal.at, &own) || !targets.all(|(to, a)| super::relay_currency::block(core, deal, to).is_some() || straight(to, a)) }
    }

    /// Выручка здесь `v` (на любое количество, в валюте сети) за вычетом пути домой; пути нет или его не посчитать — как есть. `cash` — за что заплатят (paid): валюта сети вместо R плана —
    /// путь в `v` уже учтён (sell_for.rs). Ошибок нет.
    pub async fn here(self, core: &Core, deal: &Deal, v: Option<Decimal>, paid: Option<&Paid>) -> Option<Decimal> {
        let (sum, Some(Paid { cash, home })) = (v?, paid) else { return v };
        let counted = cash.is_base() && matches!(super::deal_cash::planned(deal), Cash::Token(_));
        if !self.asks || counted {
            return v;
        }
        // Другая пара биржи: путь домой уже посчитан, второй раз — не тем маршрутом — не вычитаем.
        if let Some(home) = home {
            return Some(sum - home);
        }
        let way = Box::pin(async {
            // Снимок — как у цели: этой площадки или его самого у сделки могло ещё не быть.
            let d = super::deal_cash::sent(core, deal, &deal.at, cash)?;
            let cur = super::deal_cash::name(&d, &d.at, cash)?;
            let rate = super::deal_cash::value(&d, &d.at, cash, Decimal::ONE).ok()?;
            let wallet = super::manual_price_exec::wallet(core, &d, &d.at).ok()?;
            super::cash_return_way::more(core, &d, &d.at, (&cur, sum.checked_div(rate)?), wallet.as_ref()).await
        });
        Some(sum - way.await.unwrap_or_default())
    }

    /// Путь домой выручки `cash` с цели. Ошибки: цель не годится — почему.
    async fn there(self, core: &Core, to: &VenueId, leg: &Leg, cash: Decimal, locked: bool) -> Result<Decimal, String> {
        if !self.asks {
            return Ok(Decimal::ZERO);
        }
        let at = crate::notify::human::venue(&to.0);
        let known = leg.then.as_deref().and_then(|then| Some((then, leg.cur(then, to)?)));
        let (then, cur) = known.ok_or_else(|| format!("валюта выручки с {at} не известна: пути домой не посчитать"))?;
        let wallet = super::manual_price_exec::wallet(core, then, to)?;
        // Прежняя выручка там же и в той же валюте едет тем же выводом: цель платит только прибавку, как и «здесь».
        match super::cash_return_way::more_from(core, then, to, (&cur, cash), wallet.as_ref()).await {
            (Home::Costs(_), true) if locked => Err(format!("выручку {cur} с {at} без обмена домой не вернуть, а обмены ещё не включены (решение 770)")),
            (Home::Costs(cost), _) => Ok(cost),
            (Home::NoWay(why), _) => Err(format!("выручке {cur} с {at} домой пути нет: {why}")),
            (Home::Unknown, _) => Err(format!("затраты возврата {cur} с {at} сейчас не посчитать")),
        }
    }
}

/// Оценённая цель.
pub struct Went {
    /// Пара и снимок, с которыми она посчитана.
    pub leg: Leg,
    /// Путь домой выручки с цели, в валюте сети; 0 — его не спрашивают. Ошибка — цель не годится.
    pub way: Result<Decimal, String>,
    /// «Здесь» на том же количестве S, за вычетом своего пути домой. None — цель посчитана на всё.
    pub here: Option<Decimal>,
    /// Маршрут вывода другим контрактом монеты (recovery_route.rs). Ставит relay.rs у лучшей цели.
    pub(super) route: Option<super::recovery_route::Route>,
    /// Сколько останется у отдельной сделки группы (returned), если пары сравнивали с возвратом. None — ещё не считали.
    own: Option<Result<Decimal, String>>,
}

/// Путь домой словами — к строке оценки; его нет или не спрашивали — пусто. Ошибок нет.
fn told(way: Decimal) -> String {
    if way.is_zero() { String::new() } else { format!("; путь домой выручки — ещё {}", way.round_dp(4).normalize()) }
}

/// То же у продажи здесь: выручка до и после пути. Ошибок нет.
pub(super) fn told_here(whole: Option<Decimal>, left: Option<Decimal>) -> String {
    told(whole.zip(left).map_or(Decimal::ZERO, |(whole, left)| whole - left))
}

impl Went {
    /// Путь домой выручки с цели — к строке её оценки. Ошибок нет.
    pub(super) fn told(&self) -> String {
        told(self.way.as_ref().copied().unwrap_or_default())
    }

    /// Запас на ход цены за дорогу — по ряду пары, за которую монету там продадут. Ошибки: как у relay_reserve.rs params_at.
    pub(super) fn reserve(&self, core: &Core, deal: &Deal, to: &VenueId, a: &Asset) -> Result<super::relay_reserve::Params, String> {
        let here = super::deal_cash::sold_at(deal);
        super::relay_reserve::params_in(core, (&deal.at, &here), (to, &self.leg.cash), a, chrono::Utc::now())
    }
}

/// Оценка цели: части или причина, (S, «здесь» на S), как посчитана.
pub type Priced = (Result<Parts, String>, Option<(Decimal, Decimal)>, Box<Went>);

/// Ответ price — коробкой с типом dyn: место под расчёт пар не лежит в кадре того, кто выбирает цель (стек перегона).
pub type Ask<'a> = Pin<Box<dyn Future<Output = Priced> + Send + 'a>>;

/// Валюты, за которые сделка могла бы продать монету `a` на `to` (шапка); `locked` — стоит ли замок обменов. Ошибок нет.
pub fn pairs(core: &Core, deal: &Deal, to: &VenueId, a: &Asset, locked: bool) -> Vec<Cash> {
    let coins = rd(&core.inner.coins);
    let at = super::ticker_index::find(core, &coins, a).and_then(|e| e.at(to));
    match at {
        Some(p) => open_pairs(core, deal, p, locked),
        None => vec![first(deal, to)],
    }
}

/// Третья ли это площадка: не покупки и не продажи по плану. Ошибок нет.
fn third(deal: &Deal, at: &VenueId) -> bool {
    at != &deal.direction.buy_on && at != &deal.direction.sell_on
}

/// Первая пара площадки: своя у площадок плана, основная у третьей — за что монету продали там прошлым перегоном (DealCash.moved), новому не указ. Ошибок нет.
fn first(deal: &Deal, at: &VenueId) -> Cash {
    if third(deal, at) { Cash::Base } else { super::deal_cash::planned_at(deal, at) }
}

/// То же по записи справочника монет: зовут и под его замком, сама она его не берёт. Ошибок нет.
fn open_pairs(core: &Core, deal: &Deal, p: &Presence, locked: bool) -> Vec<Cash> {
    if locked || !third(deal, &p.venue) || super::daily_venue::is_dex(core, &p.venue.0) {
        return vec![first(deal, &p.venue)];
    }
    let more = p.more.iter().map(|x| x.cash.clone()).filter(|c| p.sells(c));
    std::iter::once(Cash::Base).filter(|c| p.sells(c)).chain(more).collect()
}

/// Продаёт ли площадка монету хоть в одной годной паре. Ошибок нет.
pub(super) fn sells(core: &Core, deal: &Deal, p: &Presence) -> bool {
    // Монета сети (Token) есть только у продажи на DEX: пулы там общие, и справочник знает одну пару.
    open_pairs(core, deal, p, super::cash_route::LOCKED).iter().any(|c| p.sells(if matches!(c, Cash::Token(_)) { &Cash::Base } else { c }))
}

/// Пары цели с их снимками и курсами. Ошибок нет.
pub fn legs(core: &Core, deal: &Deal, to: &VenueId, a: &Asset, locked: bool) -> Vec<Leg> {
    let all = pairs(core, deal, to, a, locked);
    let trip = (all.len() > 1).then(Arc::default);
    let leg = |cash: Cash| {
        let then = super::deal_cash::sent(core, deal, to, &cash);
        let unit = then.as_ref().and_then(|d| super::cash_rate::unit_of_deal(core, d));
        Leg { cash, then, unit, open: !locked, trip: trip.clone() }
    };
    all.into_iter().map(leg).collect()
}

/// Что делает: оценка цели в лучшей её паре (шапка). Принимает: ядро, сделку, цель, монету, кошелёк цели, глубину здесь F_h (None — на всё), путь домой и выручку здесь за его вычетом — ею мерят пары,
/// посчитанные на разных количествах. Ошибок сверх оценки нет.
#[allow(clippy::too_many_arguments)]
pub fn price<'a>(core: &'a Core, deal: &'a Deal, to: &'a VenueId, a: &'a Asset, acc: Option<&'a DexAccountId>, f_h: Option<Decimal>, back: Back, here: Option<Decimal>) -> Ask<'a> {
    price_as(core, deal, to, a, acc, (f_h, back, here), super::cash_route::LOCKED)
}

/// То же; `locked` — стоит ли замок обменов. Ошибок нет.
pub fn price_as<'a>(core: &'a Core, deal: &'a Deal, to: &'a VenueId, a: &'a Asset, acc: Option<&'a DexAccountId>, (f_h, back, here): (Option<Decimal>, Back, Option<Decimal>), locked: bool) -> Ask<'a> {
    Box::pin(async move {
        let mut all = legs(core, deal, to, a, locked);
        if all.len() == 1 {
            let leg = all.remove(0);
            return one(core, deal, to, a, acc, f_h, (back, locked), leg).await;
        }
        let asked = all.into_iter().map(|leg| one(core, deal, to, a, acc, f_h, (back, locked), leg));
        let mut got = futures_util::future::join_all(asked).await;
        for (r, _, went) in &mut got {
            let Ok(p) = r else { continue };
            if p.net > Decimal::ZERO && super::manual_price::needs_individual_return(core, deal) {
                let own = returned(core, deal, to, p, went).await;
                went.own = Some(own);
            }
        }
        best(core, deal, to, here, got).await
    })
}

/// Одна пара. Ошибок сверх оценки нет.
#[allow(clippy::too_many_arguments)]
fn one<'a>(core: &'a Core, deal: &'a Deal, to: &'a VenueId, a: &'a Asset, acc: Option<&'a DexAccountId>, f_h: Option<Decimal>, (back, locked): (Back, bool), leg: Leg) -> Ask<'a> {
    Box::pin(async move {
        // «Здесь» на части могло посчитаться в другой паре биржи — с меткой её пути домой.
        let mark = super::relay_part::mark(core, deal, locked);
        let (r, at) = super::relay_part::marking(&mark, Box::pin(super::relay_part_target::parts(core, deal, to, a, acc, f_h, &leg))).await;
        let way = match &r {
            Ok(p) if p.net > Decimal::ZERO => back.there(core, to, &leg, p.cash, locked).await,
            _ => Ok(Decimal::ZERO),
        };
        let own = at.map(|x| x.1);
        let here = back.here(core, deal, own, paid_as(deal, super::relay_part::noted(&mark)).as_ref()).await;
        (r, at, Box::new(Went { leg, way, here, route: None, own: None }))
    })
}

/// Сколько даст пара сверх продажи здесь, с путём домой у обеих. None — не посчиталась, не годится или не даёт ничего: стакан пуст, приход — пыль. Ошибок нет.
fn gain((r, _, went): &Priced, here: Option<Decimal>) -> Option<Decimal> {
    let net = match &went.own {
        Some(own) => *own.as_ref().ok()?,
        None => r.as_ref().ok()?.net,
    };
    if net <= Decimal::ZERO {
        return None;
    }
    Some(net - went.way.as_ref().ok()? - went.here.or(here).unwrap_or_default())
}

/// Почему не известно, что даст пара: она или её путь домой не посчитались. None — известно, хотя бы и «ничего». Ошибок нет.
fn unseen((r, _, went): &Priced) -> Option<&String> {
    match r {
        Err(e) => Some(e),
        Ok(p) if p.net <= Decimal::ZERO => None,
        Ok(_) => went.own.as_ref().and_then(|own| own.as_ref().err()).or(went.way.as_ref().err()),
    }
}

/// Лучшая пара; при равенстве — что раньше, то есть основная. Годной нет, а какую-то не посчитать — отвечает она: цель не оценена. Иначе «выручка 0» другой пары списала бы остаток в пыль
/// из-за разового сбоя. Отпавшие — строкой журнала. Ошибок нет.
async fn best(core: &Core, deal: &Deal, to: &VenueId, here: Option<Decimal>, mut got: Vec<Priced>) -> Priced {
    let mut i = 0;
    for j in 1..got.len() {
        if gain(&got[j], here) > gain(&got[i], here) {
            i = j;
        }
    }
    if gain(&got[i], here).is_none() && let Some(j) = got.iter().position(|p| unseen(p).is_some()) {
        i = j;
    }
    let out = got.swap_remove(i);
    for p in got {
        let Some(why) = unseen(&p) else { continue };
        let went = &p.2;
        let cur = went.leg.cur(deal, to).unwrap_or_default();
        let text = format!("{}: перегон на {} за {cur} не оценён: {why}", deal.id, to.0);
        core.inner.deps.log(Level::Info, "core.relay", Some(&to.0), text, None).await;
    }
    out
}

/// Сколько останется у отдельной сделки группы после возврата выручки с цели: у сделки со снимком — каждой валюты отдельно, без него — как раньше. Ошибки: возврат не посчитать — почему.
pub(super) async fn returned(core: &Core, deal: &Deal, to: &VenueId, p: &Parts, went: &Went) -> Result<Decimal, String> {
    if let Some(own) = &went.own {
        return own.clone();
    }
    match &went.leg.then {
        Some(then) => super::manual_price::own_return_at(core, then, to, (went.leg.cur(deal, to), p.cash), p.net).await,
        None => super::manual_price::individual_value(core, deal, to, p.net, p.cash).await,
    }
}
