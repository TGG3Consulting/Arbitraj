//! Файл: core/cash_return_way.rs
//! Что делает: решение 770, П6.4 — как едет часть выручки: по снимку сделки (Deal.cash), а не по нынешним настройкам.
//! - choose — при закрытии: план (Back) — если деньги лежат там и в той валюте, как в нём; деньги не в валюте сети или не на площадке плана (после перегона) — как есть, если
//!   площадка покупки держит эту валюту и принимает её по сети сделки: это решение, а не цена (судья, 31.12) — валюта лежит на бирже и торгуется, обмен ей не нужен, даже
//!   если какой-то обмен вышел бы дешевле. Нельзя как есть — самый дешёвый маршрут cash_route.rs find от места, где они лежат. Продано на площадке покупки в
//!   другой валюте — обмен на месте. Маршрута сейчас нет — часть ждёт его с деньгами на месте (cash_return_unasked.rs), маршрут ищется заново (fresh).
//! - recheck — перед первым ордером обмена: вывод валюты плана закрыт, а денег ещё не меняли — маршрут ищется заново и меняется одной записью. Начатый обмен маршрут не
//!   меняет. Годного нет — обмен ждёт справочник. Биржа сама закрыла вывод до срока (решение 731) — закрыт он для всех валют сразу: маршрут не меняется, обмен ждёт срока.
//!
//! Замок до П7.5 (cash_route.rs LOCKED) возврат не держит (судья, 31.12): он не даёт ОТКРЫТЬ сделку с деньгами не в валюте сети, а выручка в другой валюте, которая появилась по ходу
//! сделки (ввод «Продано вручную», продажа на бирже с другой основной валютой), меняется и едет сразу. find под ним лишь предпочитает маршрут без обмена, если он есть; обмен на
//! площадке покупки и вывод «как есть» его не спрашивают.
//! home_from — для сравнения «продать здесь» с целью перегона: затраты пути домой любой выручки, и прямой тоже.
//! Кто вызывает: relay_target.rs (home_from, plain), cash_return_deal.rs (choose), cash_return_unasked.rs (fresh, keep), cash_swap/run.rs (recheck), cash_return_came.rs (after), manual_price.rs (estimate). От чего зависит: cash_route.rs, cash_route_cost.rs, cash_return.rs, cash_return_drift.rs, net_ready.rs, withdraw_closed_cash.rs.
//! Настройки: через cash_route.rs.

use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::types::{Direction, Unit, VenueId};
use crate::notify::human as h;

use super::cash_return_parts::{self as parts, Spot};
use super::cash_return_state::{Change, UsdtReturn};
use super::cash_route::{Lack, No, Route};
use super::deal::Deal;
use super::deal_cash::{Back, Goes, PartWay, SwapPlan};
use super::engine::{Core, lk};
use super::size::Fail;

/// Как едет часть.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Way {
    /// Сначала обмен на месте в эту валюту; None — уходит как есть.
    pub take: Option<String>,
    /// Маршрут не из плана: записать его за частью.
    pub new: Option<Back>,
    /// Его затраты в валюте сети; None — не посчитаны или маршрут из плана.
    pub cost: Option<Decimal>,
}

impl Way {
    pub(super) fn straight() -> Way {
        Way { take: None, new: None, cost: None }
    }

    /// Словами: «обмен USDC → USDT на MEXC, вывод USDT». Ошибок нет.
    pub(super) fn words(&self, at: &VenueId, cur: &str) -> String {
        let out = self.new.as_ref().map_or(cur, |b| b.cur.as_str());
        match &self.take {
            Some(take) => format!("обмен {cur} → {take} на {}, вывод {out}", h::venue(&at.0)),
            None => format!("вывод {out} без обмена"),
        }
    }
}

/// Маршрут части: свой, если его за ней записали, иначе план сделки — если он про эти деньги. None — часть едет как есть. Ошибок нет.
pub(super) fn of<'a>(d: &'a Deal, spot: &Spot, cur: &str) -> Option<&'a Back> {
    let cash = d.cash.as_ref()?;
    if let Some(own) = cash.ways.iter().find(|x| x.at == spot.at && x.no == spot.no) {
        return Some(&own.back);
    }
    let fits = |b: &&Back| b.before.as_ref().map_or(b.cur == cur, |x| x.give == cur);
    cash.back.as_ref().filter(|_| cash.goes == Some(Goes::Route) && spot.at == d.direction.sell_on).filter(fits)
}

/// Обмен после прихода валюты `cur` этой части на площадку покупки. None — не нужен: по маршруту она и есть та, что нужна дома, или часть едет как есть. Ошибок нет.
pub(super) fn after<'a>(d: &'a Deal, spot: &Spot, cur: &str) -> Option<&'a SwapPlan> {
    let cash = d.cash.as_ref()?;
    let own = cash.ways.iter().find(|x| x.at == spot.at && x.no == spot.no).map(|x| &x.back);
    let plan = || cash.back.as_ref().filter(|_| cash.goes == Some(Goes::Route) && spot.at == d.direction.sell_on);
    own.or_else(plan).filter(|b| b.cur == cur)?.after.as_ref().filter(|x| x.give == cur)
}

/// План — продать на этой площадке DEX за R, а дома нужна не валюта сети: выручке в валюте сети (sell_for.rs) там нужен обмен. Ошибок нет.
fn instead(d: &Deal, at: &VenueId) -> bool {
    at == &d.direction.sell_on && d.cash.as_ref().is_some_and(|c| c.dex_out.is_some() && c.goes == Some(Goes::Route) && c.buy != c.unit)
}

/// Дома ли деньги: на площадке покупки и в валюте покупки. Снимок прежней сборки маршрута не знает — дома, как раньше. Ошибок нет.
pub(super) fn home(d: &Deal, at: &VenueId, cur: &str) -> bool {
    at == &d.direction.buy_on && d.cash.as_ref().is_none_or(|c| c.goes.is_none() || c.buy == cur)
}

/// Как едет выручка `amount` валюты `cur` с этого места. Принимает: ядро, сделку, место части, валюту, сумму. Ошибки: маршрута нет — почему.
pub(super) async fn choose(core: &Core, d: &Deal, spot: &Spot, (cur, amount): (&str, Decimal)) -> Result<Way, No> {
    let Some(cash) = &d.cash else { return Ok(Way::straight()) };
    if spot.at == d.direction.buy_on {
        return Ok(Way { take: Some(cash.buy.clone()), ..Way::straight() });
    }
    if let Some(back) = of(d, spot, cur) {
        if back.before.is_some() {
            planned_fits(core, d, &spot.at, (cur, amount), back).await?;
        }
        return Ok(Way { take: back.before.as_ref().map(|x| x.take.clone()), ..Way::straight() });
    }
    if cur == cash.unit {
        // Продали за валюту сети вместо R плана: маршрут — каким был бы план с такой продажей. Сейчас его нет — едет прямо, как всякая валюта сети.
        if instead(d, &spot.at)
            && let Ok((back, cost)) = search(core, d, &spot.at, (cur, amount)).await
            && back.after.is_some()
        {
            return Ok(Way { take: None, new: Some(back), cost: cost.ok().flatten() });
        }
        return Ok(Way::straight());
    }
    fresh(core, d, &spot.at, (cur, amount)).await
}

/// Маршрут по нынешним справочникам: как есть, если годится, иначе самый дешёвый. Ошибки: как у choose.
pub(super) async fn fresh(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal)) -> Result<Way, No> {
    if as_is(core, d, at, cur) {
        return Ok(Way::straight());
    }
    let (back, cost) = search(core, d, at, (cur, amount)).await?;
    Ok(Way { take: back.before.as_ref().map(|x| x.take.clone()), new: Some(back), cost: cost.ok().flatten() })
}

/// Проедет ли валюта сама и нужна ли она такой дома. Только память. Ошибок нет.
fn as_is(core: &Core, d: &Deal, at: &VenueId, cur: &str) -> bool {
    let to = &d.direction.buy_on;
    let net = super::cex_net::of_deal(&core.inner.deps.settings, d);
    // Кошельку DEX валюта не сети сама по себе не нужна: её меняют после прихода.
    let need = !super::daily_venue::is_dex(core, &to.0) || d.cash.as_ref().is_some_and(|c| c.unit == cur);
    need && super::cash_return_drift::own(core, d, (at, to), Some(cur)).is_some_and(|cur| {
        let asset = super::cash_return::route_in(core, at, to, super::cex_net::Own::Coin(net), Some(&cur));
        asset.is_ok_and(|a| closed(core, (at, to), &a).is_none())
    })
}

/// Маршруты с обменами от этого места: направление, курсы, сами маршруты и сколько валюты сети стоит единица `cur`.
struct Found {
    dir: Direction,
    unit: Unit,
    routes: Vec<Route>,
    k: Decimal,
}

/// Ошибки: годного маршрута нет — почему.
fn routes(core: &Core, d: &Deal, at: &VenueId, cur: &str) -> Result<Found, No> {
    let cash = d.cash.as_ref().ok_or("снимка валют у сделки нет")?;
    let unit = super::cash_rate::unit_of_deal(core, d).ok_or("курсов валют сделки нет")?;
    let chain = super::cash_chain::of_deal(core, d)?;
    let money = super::cash_route::Money { buy: &cash.buy, sell: cur, d: &cash.unit, chain: chain.as_ref() };
    let dir = Direction { sell_on: at.clone(), ..d.direction.clone() };
    let routes = if super::daily_venue::is_dex(core, &at.0) {
        // Монета уже продана: валюта на кошельке та, что есть.
        let no = |no: No| No { why: format!("{cur} с {} не вывести, а обмена на кошельке до вывода нет: {}", h::venue(&at.0), no.why), ..no };
        vec![super::cash_route::only(core, &dir, &money, &unit, cur).map_err(no)?]
    } else {
        super::cash_route::seek(core, &dir, &money, &unit)?
    };
    let k = unit.rates.ratio(at, cur).map_err(|no| No::rate(core, &no))?.unwrap_or(Decimal::ONE);
    Ok(Found { dir, unit, routes, k })
}

impl Found {
    /// Самый дешёвый из `routes` на сумму `amount` валюты `cur`. Ошибки: как у cheapest.
    async fn cost(&self, core: &Core, routes: &[Route], amount: Decimal) -> Result<(usize, Option<Decimal>), Vec<Fail>> {
        Box::pin(super::cash_route_cost::cheapest(core, &self.dir, &self.unit, routes, amount * self.k)).await
    }
}

/// Маршрут меняет валюту, а дойдёт меньше минимума депозита. Без обмена до вывода тратить нечего: такую часть остановит сам вывод (cash_return.rs little). Ошибок нет.
fn wasted(r: &Route, e: &Fail) -> bool {
    r.before.is_some() && super::cash_route_cost::scant(e)
}

/// Обмен не начинать: после него дойдёт меньше минимума депозита, а комиссия обмена уже потрачена. Причина начинается так же, как у вывода (cash_return.rs LITTLE). Ошибок нет.
fn too_little(at: &VenueId, (cur, amount): (&str, Decimal), e: &Fail) -> No {
    let why = format!(
        "{}: {} {cur} после обмена — {} — сумма могла бы пропасть; обмен не начат, деньги на {}",
        super::cash_return::LITTLE, amount.normalize(), e.text(), h::venue(&at.0)
    );
    No { why, lack: Lack::Little }
}

/// Обмен по маршруту плана: довезёт ли он эту сумму. Маршрута сейчас нет, цены не посчитать — как по плану. Ошибки: No — дойдёт меньше минимума депозита; дальше маршрут ищут заново (fresh).
async fn planned_fits(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal), back: &Back) -> Result<(), No> {
    let Ok(found) = routes(core, d, at, cur) else { return Ok(()) };
    let Some(r) = found.routes.iter().find(|r| Back::of(r) == *back) else { return Ok(()) };
    match found.cost(core, std::slice::from_ref(r), amount).await.map_err(super::cash_route_cost::chief) {
        Err(e) if wasted(r, &e) => Err(too_little(at, (cur, amount), &e)),
        _ => Ok(()),
    }
}

/// Самый дешёвый маршрут с обменами от этого места и его затраты в валюте сети (None — третью монету не перевести; отказ — почему не посчитать: мала сумма, нет цены). Ошибки: годного
/// маршрута нет — почему; по всем маршрутам дойдёт меньше минимума депозита (Lack::Little).
async fn search(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal)) -> Result<(Back, Result<Option<Decimal>, Fail>), No> {
    let found = routes(core, d, at, cur)?;
    let no = match found.cost(core, &found.routes, amount).await {
        Ok((i, cost)) => return Ok((Back::of(&found.routes[i]), Ok(cost))),
        Err(no) => no,
    };
    // Цены обмена сейчас нет — маршрут первый: у него меньше обменов. Но не тот, по которому дойдёт меньше минимума депозита. Причина — общая, как и была.
    let good = found.routes.iter().zip(&no).find(|(r, e)| !wasted(r, e)).map(|(r, _)| Back::of(r));
    let why = super::cash_route_cost::chief(no);
    good.ok_or_else(|| too_little(at, (cur, amount), &why)).map(|back| (back, Err(why)))
}

/// Доедет ли до дома выручка, которую только собираются получить.
pub(super) enum Home {
    /// Доедет; затраты маршрута в валюте сети.
    Costs(Decimal),
    /// Пути нет или сумма для него мала: останется на месте; почему.
    NoWay(String),
    /// Сейчас не посчитать: нет стакана, цены, свежего справочника.
    Unknown,
}

/// Что делает: путь домой для `amount` валюты `cur` с этого места — тем же поиском, что у price. Только память. Ошибок нет.
pub(super) async fn home_way(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal)) -> Home {
    match search(core, d, at, (cur, amount)).await {
        Ok((_, Ok(Some(cost)))) => Home::Costs(cost),
        Ok((_, Err(Fail::TooSmall(why)))) => Home::NoWay(why),
        Ok(_) => Home::Unknown,
        Err(no) if no.lack == Lack::Soon => Home::Unknown,
        Err(no) => Home::NoWay(no.why),
    }
}

/// Едет ли выручка в валюте `cur` с этого места прямо в валюте сети или она уже дома: её путь ничего не меняет, и до решения 770 его не спрашивали. Снимка валют нет — да. Ошибок нет.
pub(super) fn plain(d: &Deal, at: &VenueId, cur: &str) -> bool {
    let Some(cash) = &d.cash else { return true };
    if at == &d.direction.buy_on { home(d, at, cur) } else { cur == cash.unit && !instead(d, at) }
}

/// Что делает: путь домой для `amount` валюты `cur` с этого места, как бы она ни ехала: уже дома, как есть, с обменом. Возвращает: путь и нужен ли в нём обмен. Принимает: кошелёк DEX, с
/// которого она поедет. Ошибок нет.
pub(super) async fn home_from(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal), wallet: Option<&crate::core::types::DexAccountId>) -> (Home, bool) {
    let told = |r: Result<Decimal, Miss>| match r {
        Ok(cost) => Home::Costs(cost),
        Err(Miss::Small(why)) => Home::NoWay(why),
        Err(Miss::Other(_)) => Home::Unknown,
    };
    if at == &d.direction.buy_on {
        return if home(d, at, cur) { (Home::Costs(Decimal::ZERO), false) } else { (told(here(core, d, at, (cur, amount)).await), true) };
    }
    if plain(d, at, cur) || (of(d, &Spot::from(at), cur).is_none() && as_is(core, d, at, cur)) {
        return (told(unchanged(core, d, at, (cur, amount), wallet).await), false);
    }
    match search(core, d, at, (cur, amount)).await {
        Ok((back, cost)) => {
            let way = match cost {
                Ok(Some(cost)) => Home::Costs(cost),
                Err(Fail::TooSmall(why)) => Home::NoWay(why),
                _ => Home::Unknown,
            };
            (way, back.before.is_some() || back.after.is_some())
        }
        Err(no) if no.lack == Lack::Soon => (Home::Unknown, false),
        Err(no) => (Home::NoWay(no.why), false),
    }
}

/// Сколько к пути домой добавят `sum` валюты `cur`, если в ней здесь уже есть прежняя выручка сделки: вывод у них общий. Мала прежняя для возврата — дорогу оплатит эта. None — не посчитать. Ошибок нет.
pub(super) async fn more(core: &Core, d: &Deal, at: &VenueId, (cur, sum): (&str, Decimal), wallet: Option<&crate::core::types::DexAccountId>) -> Option<Decimal> {
    added(more_from(core, d, at, (cur, sum), wallet).await.0, None)
}

/// То же с причиной, если посчитать нечем, и с тем, нужен ли в пути обмен (home_from). Ошибок нет.
pub(super) async fn more_from(core: &Core, d: &Deal, at: &VenueId, (cur, sum): (&str, Decimal), wallet: Option<&crate::core::types::DexAccountId>) -> (Home, bool) {
    let had = had(d, at, cur);
    let (all, swap) = home_from(core, d, at, (cur, had + sum), wallet).await;
    if had <= Decimal::ZERO || !matches!(all, Home::Costs(_)) {
        return (all, swap);
    }
    let before = home_from(core, d, at, (cur, had), wallet).await.0;
    (added(all, Some(before)).map_or(Home::Unknown, Home::Costs), swap)
}

/// То же перед ордером: только память, без маршрутов через обмен на кошельке (quiet). None — ещё и когда других нет. Ошибок нет.
pub(super) async fn more_quiet(core: &Core, d: &Deal, at: &VenueId, (cur, sum): (&str, Decimal)) -> Option<Decimal> {
    let had = had(d, at, cur);
    let all = quiet(core, d, at, (cur, had + sum)).await.map_or_else(Home::from, Home::Costs);
    if had <= Decimal::ZERO { added(all, None) } else { added(all, Some(quiet(core, d, at, (cur, had)).await.map_or_else(Home::from, Home::Costs))) }
}

/// Прежняя выручка сделки на площадке в этой валюте. Ошибок нет.
fn had(d: &Deal, at: &VenueId, cur: &str) -> Decimal {
    parts::money(d).into_iter().flatten().filter(|m| m.at == *at && m.cur == cur).map(|m| m.amount).sum()
}

fn added(all: Home, before: Option<Home>) -> Option<Decimal> {
    let Home::Costs(all) = all else { return None };
    match before {
        None | Some(Home::NoWay(_)) => Some(all),
        Some(Home::Costs(before)) => Some(all - before),
        Some(Home::Unknown) => None,
    }
}

impl From<Miss> for Home {
    fn from(e: Miss) -> Home {
        match e {
            Miss::Small(why) => Home::NoWay(why),
            Miss::Other(_) => Home::Unknown,
        }
    }
}

/// Путь домой выручки на бирже — перед ордером: маршруты с обменом на кошельке DEX не смотрят, их котировка дочитывает узел в фоне (quote_stage.rs memory_only). Только память. Ошибки: пути нет, других
/// маршрутов нет, не посчитать.
async fn quiet(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal)) -> Result<Decimal, Miss> {
    if at == &d.direction.buy_on {
        return if home(d, at, cur) { Ok(Decimal::ZERO) } else { here(core, d, at, (cur, amount)).await };
    }
    if plain(d, at, cur) || (of(d, &Spot::from(at), cur).is_none() && as_is(core, d, at, cur)) {
        return unchanged(core, d, at, (cur, amount), None).await;
    }
    let mut found = routes(core, d, at, cur).map_err(|no| Miss::of(no.why, no.lack == Lack::Little))?;
    found.routes.retain(|r| !r.on_wallet());
    let (_, cost) = found.cost(core, &found.routes, amount).await.map_err(|no| Miss::from(super::cash_route_cost::chief(no)))?;
    cost.ok_or_else(|| Miss::Other(format!("затраты обмена {cur} на {} сейчас не посчитать", h::venue(&at.0))))
}

/// Затраты возврата валюты `cur`, которая едет как есть. Ошибки: Miss.
async fn unchanged(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal), wallet: Option<&crate::core::types::DexAccountId>) -> Result<Decimal, Miss> {
    let cargo = super::cash_return::Cargo { own: super::cex_net::Own::Coin(super::cex_net::of_deal(&core.inner.deps.settings, d)), cur: Some(cur) };
    let unit = super::cash_rate::unit_of_deal(core, d);
    let cost = super::cash_return_quote::cost(core, at, &d.direction.buy_on, wallet, amount, cargo, unit.as_ref()).await;
    cost.map_err(|e| Miss::of(e, super::cash_return_quote::too_small(core, at, &d.direction.buy_on, amount, cargo)))
}

/// Почему затрат возврата не назвать.
#[derive(Debug)]
pub(super) enum Miss {
    /// Сумма меньше минимума ордера обмена или вывода: она останется на месте.
    Small(String),
    Other(String),
}

impl Miss {
    pub(super) fn of(why: String, small: bool) -> Miss {
        if small { Miss::Small(why) } else { Miss::Other(why) }
    }

    pub(super) fn text(self) -> String {
        match self {
            Miss::Small(t) | Miss::Other(t) => t,
        }
    }
}

impl From<Fail> for Miss {
    fn from(e: Fail) -> Miss {
        match e {
            Fail::TooSmall(t) => Miss::Small(t),
            e => Miss::Other(e.to_string()),
        }
    }
}

impl From<String> for Miss {
    fn from(e: String) -> Miss {
        Miss::Other(e)
    }
}

/// Затраты обмена на площадке покупки: продано не в валюте покупки. Ошибки: сумма мала или цены обмена нет — почему.
async fn here(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (&str, Decimal)) -> Result<Decimal, Miss> {
    let cash = d.cash.as_ref().ok_or_else(|| "снимка валют у сделки нет".to_string())?;
    let unit = super::cash_rate::unit_of_deal(core, d).ok_or_else(|| "курсов валют сделки нет".to_string())?;
    let x = if super::daily_venue::is_dex(core, &at.0) {
        let chain = super::cash_chain::of_deal(core, d)?;
        let contract = super::registry_chains::cash_of(core, chain.as_ref(), cur)?;
        super::cash_route::on_wallet(core, at, &crate::core::types::Asset { chain, ticker: cur.to_string(), contract: Some(contract) }, &cash.buy)?
    } else {
        super::cash_route::on_pair(core, at, cur, &cash.buy)?
    };
    let cost = Box::pin(super::cash_route_cost::swap_cost(core, &d.direction, &unit, &x, amount)).await;
    cost?.ok_or_else(|| Miss::Other(format!("затраты обмена {cur} на {} сейчас не посчитать", h::venue(&at.0))))
}

/// Во что обойдётся вернуть `amount` валюты `cur` (None — основной валюты площадки) — для оценки продажи. None — снимка валют нет или это валюта сети: считается как раньше. Ошибки: затрат не
/// посчитать — почему.
pub async fn estimate(core: &Core, d: &Deal, at: &VenueId, money: (Option<&str>, Decimal), wallet: Option<&crate::core::types::DexAccountId>) -> Option<Result<Decimal, String>> {
    Some(price(core, d, at, money, wallet, false).await?.map_err(Miss::text))
}

/// То же, а мала ли сумма для возврата — отдельным отказом; `before_order` — перед ордером: только память, обмены на кошельке не смотрим (quiet). Ошибки: Miss.
pub(super) async fn price(core: &Core, d: &Deal, at: &VenueId, (cur, amount): (Option<&str>, Decimal), wallet: Option<&crate::core::types::DexAccountId>, before_order: bool) -> Option<Result<Decimal, Miss>> {
    let cash = d.cash.as_ref()?;
    let cur = match cur {
        Some(cur) => cur,
        None => cash.name(at, &crate::core::types::Cash::Base).ok()?,
    };
    if before_order && !plain(d, at, cur) {
        return Some(quiet(core, d, at, (cur, amount)).await);
    }
    if at == &d.direction.buy_on {
        return if home(d, at, cur) { None } else { Some(here(core, d, at, (cur, amount)).await) };
    }
    if cur == cash.unit {
        // Вместо R плана: обмен дома — тоже её затраты. Маршрута или цены сейчас нет — затраты, как раньше.
        if !instead(d, at) {
            return None;
        }
        let (_, cost) = search(core, d, at, (cur, amount)).await.ok()?;
        return cost.ok().flatten().map(Ok);
    }
    let spot = Spot::from(at);
    if of(d, &spot, cur).is_none() && as_is(core, d, at, cur) {
        return Some(unchanged(core, d, at, (cur, amount), wallet).await);
    }
    let found = search(core, d, at, (cur, amount)).await;
    let unknown = || Miss::Other(format!("затраты обмена {cur} на {} сейчас не посчитать", h::venue(&at.0)));
    Some(match found {
        Err(no) => Err(Miss::of(no.why, no.lack == Lack::Little)),
        Ok((_, Ok(cost))) => cost.ok_or_else(unknown),
        Ok((_, Err(Fail::TooSmall(t)))) => Err(Miss::Small(t)),
        Ok((_, Err(_))) => Err(unknown()),
    })
}

/// Почему валюта сейчас не проедет: биржа-отправитель её не выводит или получатель не принимает. None — проедет. Только память. Ошибок нет.
fn closed(core: &Core, (from, to): (&VenueId, &VenueId), asset: &crate::core::types::Asset) -> Option<String> {
    let cex = |v: &VenueId| !super::daily_venue::is_dex(core, &v.0);
    [(from, true), (to, false)].into_iter().filter(|(v, _)| cex(v)).find_map(|(v, out)| super::net_ready::cash_row(core, v, asset, out).err())
}

/// Записать маршрут за частью. Ошибок нет.
pub(super) fn keep(d: &mut Deal, spot: &Spot, back: Option<Back>) {
    let Some(cash) = d.cash.as_mut() else { return };
    cash.ways.retain(|x| x.at != spot.at || x.no != spot.no);
    if let Some(back) = back {
        cash.ways.push(PartWay { at: spot.at.clone(), no: spot.no, back });
    }
}

/// Что делать обмену.
pub(super) enum Recheck {
    /// Маршрут годен или менять его поздно.
    Go,
    /// Маршрут сменён: шаг читать заново.
    Changed,
    /// Обмен начинать рано: причина и сколько ждать (None — годного маршрута нет, ждём справочник).
    Wait(String, Option<Duration>),
}

/// Перед ордером обмена: проедет ли полученное. Менять маршрут можно, только пока ничего не отдано и ордера нет. Принимает: ядро, ID сделки, обмен. Ошибок нет.
pub(super) async fn recheck(core: &Core, deal: &str, c: &Change) -> Recheck {
    if !c.goes_on() || !c.given.is_zero() {
        return Recheck::Go;
    }
    // Обменяли бы — и встали перед закрытым выводом; другая валюта с той же биржи не уйдёт тоже.
    if let (Some(why), Some(shut)) = (super::withdraw_closed_cash::refusal(core, &c.from), super::withdraw_closed::left(core, &c.from)) {
        return Recheck::Wait(format!("{why} — обмен начнём, когда вывод откроется"), Some(shut.left));
    }
    let spot = c.spot();
    let Some(d) = lk(&core.inner.deals).get(deal).cloned() else { return Recheck::Go };
    // Маршрута за частью нет — обмен начат не отсюда: везти будем то, что получится.
    let Some(old) = of(&d, &spot, &c.give).filter(|b| b.cur == c.take) else { return Recheck::Go };
    let Some(why) = closed(core, (&c.from, &c.to), &old.asset) else { return Recheck::Go };
    let mut small = None;
    let new = match Box::pin(fresh(core, &d, &c.from, (&c.give, c.amount))).await {
        Ok(way) => way,
        // По всем прочим дойдёт меньше минимума депозита: ждать нечего. Обмен снимается, а часть остановит её задача — с извещением (cash_return_unasked.rs).
        Err(no) if no.lack == Lack::Little => {
            small = Some(no.why);
            Way::straight()
        }
        Err(no) => return Recheck::Wait(format!("{} сейчас не проедет ({why}), другого маршрута нет: {no}", c.take), None),
    };
    let plan = super::drawdown_pending::pending_cost(&d);
    let unit = d.cash.as_ref().map(|x| x.unit.clone()).unwrap_or_default();
    let cost = new.cost.map_or_else(|| "не посчитаны".to_string(), |x| h::amount(x, &unit));
    let changed = || format!(
        "Маршрут возврата сменён: {why}. Было — обмен {} → {} на {}, вывод {}, затраты по плану {}; стало — {}, затраты {cost}",
        c.give,
        c.take,
        h::venue(&c.at.0),
        c.take,
        h::amount(plan, &unit),
        new.words(&c.from, &c.give)
    );
    let text = small.map_or_else(changed, |no| format!("Обмен {} → {} на {} снят: {why}; {no}", c.give, c.take, h::venue(&c.at.0)));
    let done = super::cash_return_state::commit::commit(core, deal, |d| {
        if parts::part(d, &spot).and_then(UsdtReturn::swap).as_ref() != Some(c) {
            return false;
        }
        d.note(text);
        keep(d, &spot, new.new.clone());
        let state = match new.take {
            Some(take) => UsdtReturn::change(c.amount, (&c.give, &take), &spot, c.to.clone()),
            None => c.clone().as_is(),
        };
        parts::put(d, state);
        true
    });
    if done.await == Some(true) { Recheck::Changed } else { Recheck::Go }
}
