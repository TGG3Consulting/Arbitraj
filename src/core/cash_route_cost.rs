//! Файл: core/cash_route_cost.rs
//! Что делает: решение 770, раздел 5.1 проекта — сколько стоит вернуть выручку плана по маршруту (cash_route.rs): обмен до вывода, комиссия вывода, разница K двух
//! бирж, обмен после прихода. Всё — в валюте сети D, по курсам расчёта; этап строк прежний (RETURN_STAGE), обмен — своими видами SwapCex и SwapDex.
//! - Ушло — по K биржи продажи, дошло — по K биржи покупки (проект 4.1): затраты возврата = выручка в D − дошедшее в D − остатки меньше шага. Выгода обменов и
//!   разницы K гасит только их же потери: сверх нуля она в прибыль не идёт, а комиссия вывода считается целиком — отсев (bound_in.rs) вычитает её из верха прибыли.
//! - Цена обмена — снимок площадки (ask.rs view): у биржи — её стакан и ставка из памяти, у кошелька DEX — только локальные пулы, без внешних источников цены
//!   и без ожидания узла (quote_stage.rs memory_only).
//!   Котировка кошелька — одна на расчёт (Wallet): считается на первый, верхний объём подбора, меньшие берут её цену.
//! - Меньше минимума ордера обмена, вывода или депозита — TooSmall, как «меньше минимального ордера»: подбор ищет объём больше. Окончательный план сверяет
//!   минимумы и с выручкой по худшей цене (`worst` — её доля от обычной).
//! - Маршрутов несколько — самый дешёвый на эту сумму по полной цене: газ и комиссия третьей монетой переводятся в D теми же курсами, что расчёт (convert.rs).
//! - Маршрут без обменов в валюте сети — те же функции и формулы costs_withdraw.rs: число то же, что без списка валют.
//! - Докупка (`shared`): деньги группы, которые едут этим же маршрутом (coin_group.rs coming), уйдут вместе с её деньгами. Обмен стоит ей разность «вся группа с ней − группа без неё»,
//!   фиксированная комиссия вывода и газ обмена — ноль, минимумы — на сумме группы. Маршрут другой, чем у группы, — возврат свой, с полной ценой. Со своим возвратом
//!   (решение 738) цена — как у отдельной сделки.
//!
//! Кто вызывает: costs_source.rs, tip_reprice_source.rs (ret), cash_route_final.rs (priced, warm), cash_return_way.rs (cheapest, swap_cost). От чего зависит: cash_route.rs, costs_withdraw.rs, ask.rs,
//! dex_account.rs, dirctx.rs, convert.rs.
//! Настройки: exec.top_up_own_return [биржа продажи].

use std::collections::HashMap;
use std::sync::OnceLock;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cash, CoinNetworkInfo, Cost, CostKind, Direction, Quote, Side, Unit, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::events::SpotPairState;
use crate::notify::human::venue as name;
use crate::settings::read::At;

use super::cash_route::{How, Route, Routes, Swap};
use super::ask::View;
use super::deal_cash::Back;
use super::deps::Deps;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::ride_quote::marginal;
use super::size::Fail;

/// Слова отказа «дойдёт меньше минимума депозита»: по ним scant отличает его от минимума вывода и ордера.
const SCANT: &str = "меньше минимального депозита";

/// Отказ — из-за минимума депозита биржи покупки. Ошибок нет.
pub(super) fn scant(e: &Fail) -> bool {
    matches!(e, Fail::TooSmall(t) if t.contains(SCANT))
}

/// Котировки обмена на кошельке одного расчёта: валюта → ответ на наибольший спрошенный объём.
#[derive(Default)]
pub(super) struct Wallet {
    seen: tokio::sync::Mutex<HashMap<String, Quote>>,
    /// Подбор объёма: первая же котировка — на верхний объём (вся сумма сделки), дальше её цену берут все точки. Она не лучше цены меньшего объёма.
    wide: bool,
    /// Сравнение валют продажи на DEX: газ перевода с кошелька у всех один и тот же — не считается, площадка о нём не спрашивается.
    compare: bool,
    /// Докупка: что вернётся раньше неё (coin_group.rs coming) — одно на весь расчёт.
    group: OnceLock<Vec<(Option<Back>, Decimal)>>,
    /// Котировки обмена на кошельке только для денег группы: валюта → ответ, None — не ответили. Спрашивает их один подбор объёма, рядом с котировкой на весь объём.
    before: tokio::sync::Mutex<HashMap<String, Option<Quote>>>,
    /// Окончательный расчёт и сравнение валют рядом с ним: о деньгах группы отдельно не спрашивают, их долю даёт наклон цены из подбора (Purse::after).
    last: bool,
    /// Считать ли возврат докупки своим (решение 738): настройка читается один раз на расчёт.
    own: OnceLock<bool>,
}

impl Wallet {
    /// Память подбора объёма. Ошибок нет.
    pub fn wide() -> Wallet {
        Wallet { wide: true, ..Default::default() }
    }

    /// Память окончательного расчёта: обмен всей суммы он спросит сам, а деньги группы отдельно — нет. Ошибок нет.
    pub fn last() -> Wallet {
        Wallet { last: true, ..Default::default() }
    }

    /// Память сравнения валют продажи (cash_route_sale.rs). Ошибок нет.
    pub fn compare() -> Wallet {
        Wallet { compare: true, last: true, ..Default::default() }
    }

    /// Поедут ли деньги докупки вместе с группой по маршруту `r`. Ошибок нет.
    pub fn joins(&self, core: &Core, cx: &DirCtx, r: &Route) -> bool {
        self.ahead(core, cx.into(), r).is_some()
    }

    /// Сколько выручки группы (в валюте сети) уйдёт этим же маршрутом. None — такой нет: возврат у сделки свой. Ошибок нет.
    fn ahead(&self, core: &Core, t: Terms<'_>, r: &Route) -> Option<Decimal> {
        let read = || {
            let g = super::coin_ride::group_running(core, t.dir)?;
            Some(super::coin_group::coming(core, &super::coin_key::CoinKey::of(&t.dir.asset), &g))
        };
        let all = self.group.get_or_init(|| read().unwrap_or_default());
        let same = |b: &Option<Back>| b.as_ref().map_or_else(|| r.straight() && r.asset.ticker == t.quote[0], |b| *b == Back::of(r));
        let mut mine = all.iter().filter(|(b, _)| same(b)).map(|x| x.1).peekable();
        mine.peek().is_some().then(|| mine.sum())
    }
}

/// Сумма возврата в валюте сети и доля от неё, которая придёт по худшей цене продажи (1 — подбор: сверяется обычная).
#[derive(Clone, Copy)]
pub(super) struct Amount {
    pub sum: Decimal,
    pub worst: Decimal,
}

/// Условия расчёта: направление, курсы, валюта сети и биржи, у которых спрашивают цену газа.
#[derive(Clone, Copy)]
struct Terms<'a> {
    dir: &'a Direction,
    unit: Option<&'a Unit>,
    quote: &'a [String],
    cex: &'a [VenueId],
    /// Контекст расчёта до сделки; None — выручка уже получена (cheapest).
    cx: Option<&'a DirCtx>,
}

impl<'a> From<&'a DirCtx> for Terms<'a> {
    fn from(cx: &'a DirCtx) -> Self {
        Self { dir: &cx.dir, unit: cx.unit.as_ref(), quote: &cx.quote, cex: &cx.cex, cx: Some(cx) }
    }
}

/// Строка затрат: `turn` — обмен или разница K, она бывает и выгодой (меньше нуля).
struct Line {
    cost: Cost,
    turn: bool,
}

/// Деньги на шаге маршрута: сколько осталось в текущей валюте, сколько останется по худшей цене продажи и что уже потрачено.
struct Purse<'a> {
    core: &'a Core,
    t: Terms<'a>,
    wallet: &'a Wallet,
    sum: Decimal,
    low: Decimal,
    /// Деньги группы, которые едут этим же маршрутом раньше: в той же валюте, что `sum`. Ноль — не докупка.
    ahead: Decimal,
    /// Докупка со своим возвратом (решение 738): цена — на её сумму, как если бы ехала одна; минимумы — на сумме группы.
    apart: bool,
    lines: Vec<Line>,
}

/// Что делает: затраты возврата `amount` (в валюте сети) по самому дешёвому маршруту. `shared` — докупка: фиксированную часть заплатила первая сделка группы.
/// Принимает: ядро, контекст, маршруты, сумму. Ошибки: Stop — цены обмена или комиссии нет; TooSmall / TooLarge — вне правил биржи.
pub(super) async fn ret(core: &Core, cx: &DirCtx, routes: &Routes, amount: Decimal, shared: bool) -> Result<Vec<Cost>, Fail> {
    let amount = Amount { sum: amount, worst: Decimal::ONE };
    priced(core, cx, &routes.all, &routes.wallet, amount, shared).await.map(|(_, costs)| costs)
}

/// То же вместе с маршрутом, чья это цена (номер в списке), и со своей котировкой кошелька. Ошибки: как у ret; ни один не прошёл — причина, при которой подбор
/// ещё может найти объём (не Stop), если такая есть.
pub(super) async fn priced(core: &Core, cx: &DirCtx, routes: &[Route], wallet: &Wallet, amount: Amount, shared: bool) -> Result<(usize, Vec<Cost>), Fail> {
    best(core, cx.into(), routes, wallet, amount, shared).await.map_err(chief)
}

/// Причина, когда не прошёл ни один маршрут: та, при которой подбор ещё может найти объём (не Stop), если такая есть; иначе первая. Ошибок нет.
pub(super) fn chief(mut all: Vec<Fail>) -> Fail {
    if all.is_empty() {
        return Fail::Stop("маршрута возврата выручки нет".into());
    }
    let i = all.iter().position(|e| !matches!(e, Fail::Stop(_))).unwrap_or(0);
    all.swap_remove(i)
}

/// Самый дешёвый маршрут для выручки, которая уже получена: `sum` — в валюте сети, `d` — направление от места, где она лежит. Газ перевода с кошелька DEX у всех маршрутов
/// один и тот же — не считается. Возвращает: номер маршрута и его затраты в валюте сети (None — газ или третью монету не перевести). Ошибки: не прошёл ни один — отказ каждого, по порядку
/// (общая причина — chief).
pub(super) async fn cheapest(core: &Core, d: &Direction, unit: &Unit, routes: &[Route], sum: Decimal) -> Result<(usize, Option<Decimal>), Vec<Fail>> {
    let quote = [unit.d().to_string()];
    let cex = exchanges(core);
    let t = Terms { dir: d, unit: Some(unit), quote: &quote, cex: &cex, cx: None };
    let (i, costs) = best(core, t, routes, &Wallet::compare(), Amount { sum, worst: Decimal::ONE }, false).await?;
    Ok((i, total(core, t, &costs).await))
}

/// Затраты одного обмена `sum` валюты `x.give` на месте, в валюте сети: выгода в плюс не идёт. None — газ или третью монету не перевести. Ошибки: как у ret.
pub(super) async fn swap_cost(core: &Core, d: &Direction, unit: &Unit, x: &Swap, sum: Decimal) -> Result<Option<Decimal>, Fail> {
    let (quote, cex) = ([unit.d().to_string()], exchanges(core));
    let t = Terms { dir: d, unit: Some(unit), quote: &quote, cex: &cex, cx: None };
    let mut p = Purse { core, t, wallet: &Wallet::compare(), sum, low: sum, ahead: Decimal::ZERO, apart: false, lines: vec![] };
    p.swap(x).await?;
    Ok(total(core, t, &p.settled()).await)
}

/// Включённые биржи: у них спрашивают цену газа и третьей монеты. Ошибок нет.
fn exchanges(core: &Core) -> Vec<VenueId> {
    super::engine::rd(&core.inner.kinds).iter().filter(|(v, k)| *k == VenueKind::Cex && super::registry_sync::enabled(core, v)).map(|(v, _)| v.clone()).collect()
}

async fn best(core: &Core, cx: Terms<'_>, routes: &[Route], wallet: &Wallet, amount: Amount, shared: bool) -> Result<(usize, Vec<Cost>), Vec<Fail>> {
    let (mut good, mut no) = (vec![], vec![]);
    for (i, r) in routes.iter().enumerate() {
        match one(core, cx, r, wallet, amount, shared).await {
            Ok(costs) => good.push((i, costs)),
            Err(e) => no.push(e),
        }
    }
    let mut best = 0;
    if good.len() > 1 {
        let mut had = None;
        for (n, (_, costs)) in good.iter().enumerate() {
            // Цены третьей монеты нет — маршрут не сравнить: он идёт, только если других нет.
            let Some(sum) = total(core, cx, costs).await else { continue };
            if had.is_none_or(|x| sum < x) {
                (had, best) = (Some(sum), n);
            }
        }
    }
    if good.is_empty() {
        return Err(no);
    }
    Ok(good.swap_remove(best))
}

/// Полная цена маршрута в валюте сети: газ и третья монета — теми же курсами, что расчёт. None — курса нет. Ошибок нет.
pub(super) async fn full(core: &Core, cx: &DirCtx, costs: &[Cost]) -> Option<Decimal> {
    total(core, cx.into(), costs).await
}

async fn total(core: &Core, cx: Terms<'_>, costs: &[Cost]) -> Option<Decimal> {
    let rates = super::convert::rates(&core.inner.deps, cx.cex, cx.quote.to_vec(), "", Decimal::ZERO, costs, cx.unit).await.ok()?;
    costs.iter().map(|c| super::convert::to_usdt(c, &rates).ok()).sum()
}

/// Котировка обмена на кошельке — заранее, рядом с котировкой покупки: дальше расчёт берёт её из памяти. Объём — сверху: вся монета по лучшему покупателю.
/// Принимает: количество монеты на бирже покупки. Ошибок нет: не вышло — цену спросит сам расчёт и назовёт причину.
pub(super) async fn warm(core: &Core, cx: &DirCtx, routes: &[Route], wallet: &Wallet, qty: Decimal, shared: bool) {
    let d = &cx.dir;
    let best = {
        let m = crate::market_rd!(core.inner.market);
        super::ask::unit_best(&m, &d.sell_on, &cx.b.ticker, &d.sell_cash, Side::Sell, cx.unit.as_ref())
    };
    let (Some(best), Ok(qty)) = (best, cx.units_b_per_a.to_sell(qty)) else { return };
    let amount = Amount { sum: qty * best.get(), worst: Decimal::ONE };
    for r in routes.iter().filter(|r| r.on_wallet()) {
        let _ = one(core, cx.into(), r, wallet, amount, shared).await;
    }
}

/// Затраты одного маршрута. Ошибки: как у ret.
async fn one(core: &Core, cx: Terms<'_>, r: &Route, wallet: &Wallet, amount: Amount, shared: bool) -> Result<Vec<Cost>, Fail> {
    let deps = &core.inner.deps;
    let from = &cx.dir.sell_on;
    // Общий возврат — только с теми, кто едет этим же маршрутом (coin_group.rs Way): остальные ничего за докупку не платят.
    let ahead = if shared { wallet.ahead(core, cx, r) } else { None };
    let shared = ahead.is_some();
    let apart = shared && *wallet.own.get_or_init(|| own_return(deps, from));
    let mut p = Purse { core, t: cx, wallet, sum: amount.sum, low: amount.sum * amount.worst, ahead: ahead.unwrap_or_default(), apart, lines: vec![] };
    if r.out.is_none() {
        // С кошелька DEX — газ перевода, прежняя цена; у докупки его заплатила первая сделка группы.
        let costs = match (shared, cx.cx.filter(|_| !wallet.compare)) {
            (_, None) => vec![],
            (true, Some(cx)) => super::costs_withdraw::top_up_return(deps, cx, p.sum)?,
            (false, Some(cx)) => super::costs_withdraw::return_b(deps, cx, p.sum).await?,
        };
        costs.into_iter().for_each(|c| p.paid(c));
        if !r.sold.is_base() {
            // Монету продали за саму R: выручка в D → в неё, по той же K, что перевела котировку.
            let k = p.k(from, &r.asset.ticker)?;
            p.over(k);
        }
    } else {
        // Выручка в D → в валюту пары продажи: по той же K, что перевела котировку.
        let k = p.k(from, r.before.as_ref().map_or(&r.asset.ticker, |x| &x.give))?;
        p.over(k);
    }
    if let Some(x) = &r.before {
        p.swap(x).await?;
    }
    if let Some(i) = &r.out {
        let k = p.k(from, &r.asset.ticker)?;
        let fee = if shared { shared_fee(i, p.sum, apart)? } else { super::costs_withdraw::cex_return_fee(i, p.sum)?.amount };
        // Деньги группы уходят вместе: минимум вывода — на её сумме, а выше наибольшего она уйдёт кусками.
        if shared && let Err(e @ Fail::TooSmall(_)) = super::costs_withdraw::cex_return_fee(i, p.ahead + p.low) {
            return Err(e);
        }
        p.ahead -= i.fee_for(p.ahead).unwrap_or_default().min(p.ahead);
        p.low -= if shared || p.low == p.sum { fee } else { super::costs_withdraw::cex_return_fee(i, p.low)?.amount };
        p.sum -= fee;
        p.paid(Cost::new(CostKind::WithdrawFee, fee * k, cx.quote[0].clone(), false));
        if let Some(to) = &r.into {
            // Та же сумма на бирже покупки стоит по её K.
            p.turned(CostKind::UsdtReturn, p.sum * (k - p.k(&to.venue, &r.asset.ticker)?));
        }
    }
    let come = p.ahead + p.low;
    if let Some(min) = r.into.as_ref().and_then(|i| i.deposit_min).filter(|min| come < *min) {
        let t = format!("возврат {} {} на {} {SCANT} {min}", come.round_dp(4), r.asset.ticker, name(&cx.dir.buy_on.0));
        return Err(Fail::TooSmall(t));
    }
    if let Some(x) = &r.after {
        p.swap(x).await?;
    }
    Ok(p.settled())
}

/// Считать ли возврат докупки своим (решение 738): настройка биржи продажи. Ошибок нет.
fn own_return(deps: &Deps, from: &VenueId) -> bool {
    let at = At { venue: Some(&from.0), coin: None };
    deps.settings.flag("exec.top_up_own_return", at).unwrap_or(false)
}

/// Комиссия вывода у докупки, как costs_withdraw.rs top_up_return: своя доля, а со своим возвратом (решение 738) — вся. Ошибки: Stop — комиссия неизвестна.
fn shared_fee(i: &CoinNetworkInfo, sum: Decimal, apart: bool) -> Result<Decimal, Fail> {
    let sum = sum.max(Decimal::ZERO);
    let unknown = || Fail::Stop(format!("{}: комиссия вывода {} в сети {} неизвестна", i.venue.0, i.asset.ticker, i.network));
    let all = i.fee_for(sum).ok_or_else(unknown)?;
    Ok(if apart { all } else { i.withdraw_fee_pct.unwrap_or_default() * sum })
}

/// Комиссия ответа, взятая этой валютой. Ошибок нет.
pub(super) fn fee_in(q: &Quote, cur: &str) -> Decimal {
    q.costs.iter().filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == cur).map(|c| c.amount).sum()
}

/// «обмен USDC → USDT на MEXC». Ошибок нет.
fn what(x: &Swap) -> String {
    format!("обмен {} → {} на {}", x.give, x.take, name(&x.at.0))
}

/// Ответ на котировку обмена. Ошибки — с площадкой и парой: TooLarge — у пулов нет пути на такой объём (меньший может пройти, как costs_quote.rs classify);
/// Stop — остальное.
fn told<T>(x: &Swap, q: Result<T, GatewayError>) -> Result<T, Fail> {
    q.map_err(|e| {
        let t = format!("{}: {}", what(x), e.message);
        if e.code == ErrorCode::NoRoute { Fail::TooLarge(t) } else { Fail::Stop(t) }
    })
}

/// Глубины хватает на весь обмен. Ошибки: TooLarge.
fn deep(x: &Swap, q: &Quote, qty: Decimal) -> Result<(), Fail> {
    if q.fillable_qty >= qty {
        return Ok(());
    }
    Err(Fail::TooLarge(format!("{}: глубины {} меньше {qty}", what(x), q.fillable_qty)))
}

impl Purse<'_> {
    /// Обычная затрата. Ошибок нет.
    fn paid(&mut self, cost: Cost) {
        self.lines.push(Line { cost, turn: false });
    }

    /// Потеря (или выгода — меньше нуля) обмена или разницы K, в валюте сети. Ошибок нет.
    fn turned(&mut self, kind: CostKind, lost: Decimal) {
        if kind != CostKind::UsdtReturn || !lost.is_zero() {
            self.lines.push(Line { cost: Cost::new(kind, lost, self.t.quote[0].clone(), false), turn: true });
        }
    }

    /// Строки затрат: выгода одних обменов гасит потери других, но в прибыль не идёт. Ошибок нет.
    fn settled(self) -> Vec<Cost> {
        let mut gain: Decimal = self.lines.iter().filter(|l| l.turn).map(|l| (-l.cost.amount).max(Decimal::ZERO)).sum();
        let row = |mut l: Line| {
            if l.turn {
                let lost = l.cost.amount.max(Decimal::ZERO);
                let off = lost.min(gain);
                gain -= off;
                l.cost.amount = lost - off;
            }
            l.cost
        };
        self.lines.into_iter().map(row).collect()
    }

    /// Сколько D стоит единица валюты на этой площадке; у кошелька DEX — по K биржи направления. Ошибки: Stop — нет K.
    fn k(&self, at: &VenueId, cur: &str) -> Result<Decimal, Fail> {
        let unit = self.t.unit.ok_or_else(|| Fail::Stop("курсов валют у расчёта нет".into()))?;
        let d = self.t.dir;
        let other = if at == &d.buy_on { &d.sell_on } else { &d.buy_on };
        let k = unit.rates.ratio(at, cur).or_else(|no| {
            let dex = super::daily_venue::is_dex(self.core, &at.0);
            if dex { unit.rates.ratio(other, cur) } else { Err(no) }
        });
        k.map(|x| x.unwrap_or(Decimal::ONE)).map_err(|no| Fail::Stop(no.to_string()))
    }

    /// Из валюты сети — в валюту с курсом `k`. Ошибок нет.
    fn over(&mut self, k: Decimal) {
        (self.sum, self.low, self.ahead) = (self.sum / k, self.low / k, self.ahead / k);
    }

    /// Чей объём уйдёт в стакан раньше: деньги группы, а со своим возвратом — ничей. Ошибок нет.
    fn first(&self) -> Decimal {
        if self.apart { Decimal::ZERO } else { self.ahead }
    }

    /// Обмен всей суммы: остаток меньше шага дальше не едет, но и не потерян. Докупка платит разность «вся группа с ней − группа без неё». Ошибки: как у ret.
    async fn swap(&mut self, x: &Swap) -> Result<(), Fail> {
        let (kind, got, rest, group) = match &x.how {
            How::Pair { base, cash, buy, rules } => {
                let (got, rest, group) = self.on_pair(x, (base, cash, *buy), rules).await?;
                (CostKind::SwapCex, got, rest, group)
            }
            How::Wallet(asset) => {
                let (got, group) = self.on_wallet(x, asset).await?;
                (CostKind::SwapDex, got, Decimal::ZERO, group)
            }
        };
        let lost = (self.sum - rest) * self.k(&x.at, &x.give)? - got * self.k(&x.at, &x.take)?;
        self.turned(kind, lost);
        self.low = if self.low == self.sum { got } else { got * self.low / self.sum };
        self.ahead = if self.apart { (self.ahead * got).checked_div(self.sum).unwrap_or_default() } else { group };
        self.sum = got;
        Ok(())
    }

    /// Сколько валюты `give` вернёт сделка на весь её лимит — по ценам «Живого экрана». None — цен или лимита нет. Ошибок нет.
    fn top(&self, give: &str) -> Option<Decimal> {
        let d = self.t.dir;
        let cap = super::limits_parts::parts(self.core, d, &super::dry::Mode::Live).ok()?.cap();
        let (buy, sell) = super::engine::rd(&self.core.inner.spreads).get(d)?.prices.as_ref().map(|p| (p.buy, p.sell))?;
        (cap * sell).checked_div(buy)?.checked_div(self.k(&d.sell_on, give).ok()?)
    }

    /// Обмен на кошельке DEX за валюту сети: сколько получим мы и сколько — группа до нас. Газ и прочее, чего нет в цене, — своими строками. Ошибки: как у ret.
    async fn on_wallet(&mut self, x: &Swap, asset: &Asset) -> Result<(Decimal, Decimal), Fail> {
        let off = self.first();
        let all = off + self.sum;
        let mut seen = self.wallet.seen.lock().await;
        let mut before = self.wallet.before.lock().await;
        let short = seen.get(&asset.ticker).is_none_or(|q| q.qty < all);
        let alone = off > Decimal::ZERO && !self.wallet.last && !before.contains_key(&asset.ticker);
        if short || alone {
            let venue = super::dex_account::venue_dir(&self.core.inner.deps, self.t.dir, &x.at).await?;
            // Снимок узел не ждёт: разрешения кошелька на эту валюту читаются в общую память фоном, нет их — газ approve считается нужным.
            let door = super::ask::Ask::of_coin(venue.as_ref(), asset.clone(), &Cash::Base, None);
            let view = told(x, crate::gateway::quote_stage::memory_only(door.view(Side::Sell)).await)?;
            let top = self.top(&x.give).map(|top| off + top).filter(|top| self.wallet.wide && *top > all);
            let whole = async {
                if !short {
                    return Ok(None);
                }
                let wide = match top {
                    Some(top) => view.price_own(top).await.ok(),
                    None => None,
                };
                // На верхний объём у пулов пути нет — цена этого.
                match wide.filter(|q| q.fillable_qty >= all) {
                    Some(q) => Ok(Some(q)),
                    None => told(x, view.price_own(all).await).map(Some),
                }
            };
            let group = async { if alone { Some(view.price_own(off).await.ok()) } else { None } };
            let (whole, group) = tokio::join!(whole, group);
            let rates = &self.core.inner.cash_rates;
            // Оба ответа этого вызова — одного снимка пулов.
            let together = group.is_some() && matches!(whole, Ok(Some(_)));
            if let Some(first) = group {
                // Не ответили — тоже ответ: второй раз не спрашиваем, даже если не вышла котировка всего объёма. Наклон прежнего замера к нему не относится.
                before.insert(asset.ticker.clone(), first);
                rates.sloped(&x.at, &x.give, None);
            }
            whole?.into_iter().for_each(|q| drop(seen.insert(asset.ticker.clone(), q)));
            // По двум ответам виден наклон цены: он нужен расчётам без котировки денег группы. Средняя — за исполнимое, а не за спрошенное.
            if let (Some(q), Some(first)) = (seen.get(&asset.ticker), before.get(&asset.ticker)) {
                let more = |a: &Quote| q.fillable_qty - a.fillable_qty;
                let slope = first.as_ref().filter(|a| more(a) > Decimal::ZERO).map(|a| (a.avg_price - q.avg_price) / more(a));
                if together {
                    // Меньше нуля — округление: пул ровный.
                    rates.sloped(&x.at, &x.give, slope.map(|x| x.max(Decimal::ZERO)));
                } else if slope.is_some_and(|x| x >= Decimal::ZERO) {
                    // Меньше нуля — между вызовами сдвинулись сами пулы: это не наклон.
                    rates.sloped(&x.at, &x.give, slope);
                }
            }
        }
        let q = &seen[&asset.ticker];
        deep(x, q, all)?;
        if off.is_zero() {
            let (got, more) = (self.sum * q.avg_price, q.costs.iter().filter(|c| !c.in_price).cloned().collect::<Vec<_>>());
            drop((seen, before));
            more.into_iter().for_each(|c| self.paid(c));
            return Ok((got, Decimal::ZERO));
        }
        let ours = match before.get(&asset.ticker).and_then(Option::as_ref).filter(|a| a.qty < q.qty && a.fillable_qty >= a.qty) {
            // Наша цена — та, что останется после денег группы.
            Some(first) => marginal(q, first, q.qty - first.qty, first.qty).avg_price,
            None => self.after(x, q.avg_price, off, all)?,
        };
        // Газ обмена у группы один, его заплатила первая сделка.
        let got = self.sum * ours;
        Ok((got, (all * q.avg_price - got).max(Decimal::ZERO)))
    }

    /// Наша цена обмена на кошельке после денег группы `off`, когда отдельной котировки на них нет: `avg` — средняя на весь объём `all`. Цена падает с объёмом ровно — тогда на
    /// отрезке после `off` она ниже средней на наклон × `off`. Наклон измерил подбор; сдвинулась вся цена или изменились деньги группы — он тот же. Не измерен — вся
    /// разница средней с курсами валют считается падением от объёма: постоянная её часть (комиссия пула) ложится на нас лишней долей `off / all`; если же пул даёт больше курса, на ту же
    /// долю этого излишка цена выше настоящей. Ошибки: Stop — нет K.
    fn after(&self, x: &Swap, avg: Decimal, off: Decimal, all: Decimal) -> Result<Decimal, Fail> {
        let down = match self.core.inner.cash_rates.slope(&x.at, &x.give) {
            Some(slope) => slope * off,
            None => {
                let even = self.k(&x.at, &x.give)?.checked_div(self.k(&x.at, &x.take)?).unwrap_or(avg);
                ((even - avg).max(Decimal::ZERO) * off).checked_div(all).unwrap_or_default()
            }
        };
        Ok((avg - down).max(Decimal::ZERO))
    }

    /// Обмен парой биржи по снимку её стакана. Возвращает: получено нетто, остаток отдаваемой валюты, сколько получит группа до нас. Ошибки: как у ret.
    async fn on_pair(&mut self, x: &Swap, (base, cash, buy): (&str, &Cash, bool), rules: &SpotPairState) -> Result<(Decimal, Decimal, Decimal), Fail> {
        let gw = told(x, self.core.inner.deps.gw.get(&x.at).await)?;
        let on = Asset { chain: None, ticker: base.to_string(), contract: None };
        let side = if buy { Side::Buy } else { Side::Sell };
        let view = told(x, super::ask::Ask::of_coin(gw.as_ref(), on, cash, None).view(side).await)?;
        let off = self.first();
        // Доля обмена, которая останется по худшей цене продажи монеты: минимумы ордера должна пройти и она — вместе с деньгами группы.
        let (least, all) = (self.ahead + self.low, off + self.sum);
        let part = if least == all { Decimal::ONE } else { least.checked_div(all).unwrap_or(Decimal::ONE) };
        let small = |qty: Decimal| qty <= Decimal::ZERO || rules.min_qty.is_some_and(|min| qty * part < min);
        let whole = match filled(x, &view, buy, rules, all, small).await? {
            Ok(q) => q,
            Err(qty) => return Err(Fail::TooSmall(format!("{}: {qty} {base} меньше минимума ордера", what(x)))),
        };
        deep(x, &whole, whole.qty)?;
        if let Some(min) = rules.min_notional.filter(|min| whole.qty * whole.avg_price * part < *min) {
            return Err(Fail::TooSmall(format!("{}: сумма {} меньше минимума ордера {min}", what(x), (whole.qty * whole.avg_price * part).round_dp(4))));
        }
        let first = match off > Decimal::ZERO {
            true => filled(x, &view, buy, rules, off, |qty| qty <= Decimal::ZERO).await?.ok(),
            false => None,
        };
        // Докупка: наша часть — после денег группы.
        let q = first.as_ref().map_or_else(|| whole.clone(), |a| marginal(&whole, a, whole.qty - a.qty, a.qty));
        let over = |max: Option<Decimal>, x: Decimal| max.is_some_and(|max| !max.is_zero() && x > max);
        if over(rules.max_qty, q.qty) || over(rules.max_notional, q.qty * q.avg_price) {
            return Err(Fail::TooLarge(format!("{}: больше наибольшего ордера", what(x))));
        }
        // Комиссия монетой скидки названа суммой в валюте пары, третьей монетой — в ней самой: своей строкой, цену найдёт convert.rs.
        let third = |c: &&Cost| !c.in_price && (c.paid_in.is_some() || (c.asset != x.give && c.asset != x.take));
        for c in q.costs.iter().filter(third) {
            let mut c = Cost { kind: CostKind::SwapCex, paid_in: None, ..c.clone() };
            if c.asset == x.give || c.asset == x.take {
                c.amount *= self.k(&x.at, &c.asset)?;
                c.asset.clone_from(&self.t.quote[0]);
            }
            self.paid(c);
        }
        let got = |q: &Quote| (if buy { q.qty } else { q.qty * q.avg_price }) - fee_in(q, &x.take);
        // Деньги группы меньше шага: обменяет их только вместе с нашими — остаток у всех один.
        let rest = off + self.sum - spent(x, buy, &whole) - first.as_ref().map_or(off, |a| off - spent(x, buy, a));
        Ok((got(&q), rest, first.as_ref().map(got).unwrap_or_default()))
    }
}

/// Сколько отдаваемой валюты уйдёт на ордер. Ошибок нет.
fn spent(x: &Swap, buy: bool, q: &Quote) -> Decimal {
    let sum = if buy { q.qty * q.avg_price } else { q.qty };
    sum + fee_in(q, &x.give)
}

/// Котировка обмена `sum` отдаваемой валюты по снимку пары: количество — базовой, по шагу и не дороже суммы. Возвращает: Err(количество) — оно мало (`small`). Ошибки: как у ret.
async fn filled(x: &Swap, view: &View, buy: bool, rules: &SpotPairState, sum: Decimal, small: impl Fn(Decimal) -> bool) -> Result<Result<Quote, Decimal>, Fail> {
    let floor = |q: Decimal| ((q / rules.step_size).floor() * rules.step_size).normalize();
    let mut qty = floor(sum);
    if buy {
        // Сколько базовой купим на всю сумму с комиссией: цена и ставка — из ответа на близкий объём.
        let probe = told(x, view.price_own(qty.max(rules.step_size)).await)?;
        let paid = probe.fillable_qty * probe.avg_price;
        if paid <= Decimal::ZERO {
            return Err(Fail::Stop(format!("{}: цены нет", what(x))));
        }
        qty = floor(sum / (probe.avg_price * (Decimal::ONE + fee_in(&probe, &x.give) / paid)));
    }
    if small(qty) {
        return Ok(Err(qty));
    }
    let mut q = told(x, view.price_own(qty).await)?;
    // На полном объёме цена могла стать хуже: сверх денег сделки не меняем.
    while spent(x, buy, &q) > sum && qty > rules.step_size {
        qty = floor(qty * sum / spent(x, buy, &q)).min(qty - rules.step_size);
        q = told(x, view.price_own(qty).await)?;
    }
    Ok(Ok(Quote { qty, ..q }))
}
