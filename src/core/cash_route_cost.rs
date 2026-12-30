//! Файл: core/cash_route_cost.rs
//! Что делает: решение 770, раздел 5.1 проекта — сколько стоит вернуть выручку плана по маршруту (cash_route.rs): обмен до вывода, комиссия вывода, обмен после
//! прихода. Всё — в валюте сети D, по курсам расчёта; этап строк прежний (RETURN_STAGE), обмен — своими видами SwapCex и SwapDex.
//! - Обмен: отдали − получили нетто − остаток меньше шага, каждое по K. Цена и комиссия — ответ биржи на пару обмена (дверь ask.rs), правила пары — в её валюте.
//!   Обмен выгоднее K — затрата 0, а не доход: отсев (bound_in.rs) считает границу прибыли без обмена.
//! - Меньше минимума ордера обмена, вывода или депозита — TooSmall, как «меньше минимального ордера»: подбор ищет объём больше.
//! - Маршрутов несколько — самый дешёвый на эту сумму.
//! - Маршрут без обменов в валюте сети — те же функции и формулы costs_withdraw.rs: число то же, что без списка валют.
//! - Докупка (`shared`) платит обмен на свою сумму; разность стоимости «вся группа − уже в группе» и минимумы на сумме группы — пакет П7.1.
//!
//! Кто вызывает: costs_source.rs (ret), cash_route.rs (chosen, fits). От чего зависит: cash_route.rs, costs_withdraw.rs, ask.rs, dex_account.rs, dirctx.rs.
//! Настройки: exec.top_up_own_return [биржа продажи].

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cash, CoinNetworkInfo, Cost, CostKind, Quote, Side, VenueId};
use crate::gateway::errors::GatewayError;
use crate::gateway::events::SpotPairState;
use crate::notify::human::venue as name;
use crate::settings::read::At;

use super::cash_route::{How, Route, Swap};
use super::deps::Deps;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::size::Fail;

/// Деньги на шаге маршрута: сколько осталось в текущей валюте и что уже потрачено.
struct Purse<'a> {
    cx: &'a DirCtx,
    sum: Decimal,
    costs: Vec<Cost>,
}

/// Что делает: затраты возврата `amount` (в валюте сети) по самому дешёвому маршруту. `shared` — докупка: фиксированную часть заплатила первая сделка группы.
/// Принимает: ядро, контекст, маршруты, сумму. Ошибки: Stop — цены обмена или комиссии нет; TooSmall / TooLarge — вне правил биржи.
pub(super) async fn ret(core: &Core, cx: &DirCtx, routes: &[Route], amount: Decimal, shared: bool) -> Result<Vec<Cost>, Fail> {
    cheapest(core, cx, routes, amount, shared).await.map(|(_, costs)| costs)
}

/// Маршрут, чья цена вошла в расчёт на эту сумму. Ошибки: как у ret.
pub(super) async fn chosen(core: &Core, cx: &DirCtx, routes: &[Route], amount: Decimal, shared: bool) -> Result<Route, Fail> {
    if let [only] = routes {
        return Ok(only.clone());
    }
    cheapest(core, cx, routes, amount, shared).await.map(|(i, _)| routes[i].clone())
}

/// Худшая выручка плана `low` проходит минимумы маршрута. Ошибки: TooSmall. Прочие отказы на ней решения не меняют: маршрут уже посчитан на обычной.
pub(super) async fn fits(core: &Core, cx: &DirCtx, r: &Route, low: Decimal) -> Result<(), Fail> {
    match one(core, cx, r, low, false).await {
        Err(e @ Fail::TooSmall(_)) => Err(e),
        _ => Ok(()),
    }
}

/// Самый дешёвый маршрут: его номер и затраты. Ошибки: ни один не прошёл — причина первого.
async fn cheapest(core: &Core, cx: &DirCtx, routes: &[Route], amount: Decimal, shared: bool) -> Result<(usize, Vec<Cost>), Fail> {
    let mut best: Option<(Decimal, usize, Vec<Cost>)> = None;
    let mut no = None;
    for (i, r) in routes.iter().enumerate() {
        match one(core, cx, r, amount, shared).await {
            Ok(costs) => {
                // Монеты газа и скидки сравниваются отдельно от денег: без их цены маршруты не сравнить, а у маршрутов одной биржи они одни и те же.
                let sum = costs.iter().filter(|c| cx.quote.contains(&c.asset)).map(|c| c.amount).sum();
                if best.as_ref().is_none_or(|(had, _, _)| sum < *had) {
                    best = Some((sum, i, costs));
                }
            }
            Err(e) => no = no.or(Some(e)),
        }
    }
    match (best, no) {
        (Some((_, i, costs)), _) => Ok((i, costs)),
        (None, Some(e)) => Err(e),
        (None, None) => Err(Fail::Stop("маршрута возврата выручки нет".into())),
    }
}

/// Затраты одного маршрута. Ошибки: как у ret.
async fn one(core: &Core, cx: &DirCtx, r: &Route, amount: Decimal, shared: bool) -> Result<Vec<Cost>, Fail> {
    let deps = &core.inner.deps;
    let from = &cx.dir.sell_on;
    let mut p = Purse { cx, sum: amount, costs: vec![] };
    if r.out.is_none() {
        // С кошелька DEX — газ перевода, прежняя цена; у докупки его заплатила первая сделка группы.
        p.costs = if shared { super::costs_withdraw::top_up_return(deps, cx, amount)? } else { super::costs_withdraw::return_b(deps, cx, amount).await? };
    } else {
        // Выручка в D → в валюту пары продажи: по той же K, что перевела котировку.
        let give = r.before.as_ref().map_or(&r.asset.ticker, |x| &x.give);
        p.sum = amount / p.k(from, give)?;
    }
    if let Some(x) = &r.before {
        p.swap(core, x).await?;
    }
    if let Some(i) = &r.out {
        let fee = if shared { shared_fee(deps, i, p.sum)? } else { super::costs_withdraw::cex_return_fee(i, p.sum)?.amount };
        p.sum -= fee;
        let cost = fee * p.k(from, &r.asset.ticker)?;
        p.costs.push(Cost::new(CostKind::WithdrawFee, cost, cx.quote[0].clone(), false));
    }
    if let Some(min) = r.into.as_ref().and_then(|i| i.deposit_min).filter(|min| !shared && p.sum < *min) {
        let t = format!("возврат {} {} на {} меньше минимального депозита {min}", p.sum.round_dp(4), r.asset.ticker, name(&cx.dir.buy_on.0));
        return Err(Fail::TooSmall(t));
    }
    if let Some(x) = &r.after {
        p.swap(core, x).await?;
    }
    Ok(p.costs)
}

/// Комиссия вывода у докупки, как costs_withdraw.rs top_up_return: своя доля, а со своим возвратом (решение 738) — вся. Минимум вывода проверяется на общем
/// возврате группы. Ошибки: Stop — комиссия неизвестна.
fn shared_fee(deps: &Deps, i: &CoinNetworkInfo, sum: Decimal) -> Result<Decimal, Fail> {
    let sum = sum.max(Decimal::ZERO);
    let unknown = || Fail::Stop(format!("{}: комиссия вывода {} в сети {} неизвестна", i.venue.0, i.asset.ticker, i.network));
    let all = i.fee_for(sum).ok_or_else(unknown)?;
    let at = At { venue: Some(&i.venue.0), coin: None };
    let own = deps.settings.flag("exec.top_up_own_return", at).unwrap_or(false);
    Ok(if own { all } else { i.withdraw_fee_pct.unwrap_or_default() * sum })
}

/// Комиссия ответа, взятая этой валютой. Ошибок нет.
fn fee_in(q: &Quote, cur: &str) -> Decimal {
    q.costs.iter().filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == cur).map(|c| c.amount).sum()
}

/// «обмен USDC → USDT на MEXC». Ошибок нет.
fn what(x: &Swap) -> String {
    format!("обмен {} → {} на {}", x.give, x.take, name(&x.at.0))
}

/// Ответ на котировку обмена. Ошибки: Stop — с площадкой и парой.
fn told(x: &Swap, q: Result<Quote, GatewayError>) -> Result<Quote, Fail> {
    q.map_err(|e| Fail::Stop(format!("{}: {}", what(x), e.message)))
}

/// Глубины хватает на весь обмен. Ошибки: TooLarge.
fn deep(x: &Swap, q: &Quote, qty: Decimal) -> Result<(), Fail> {
    if q.fillable_qty >= qty {
        return Ok(());
    }
    Err(Fail::TooLarge(format!("{}: глубины {} меньше {qty}", what(x), q.fillable_qty)))
}

impl Purse<'_> {
    /// Сколько D стоит единица валюты на этой площадке; у кошелька DEX — по K биржи направления. Ошибки: Stop — нет K.
    fn k(&self, at: &VenueId, cur: &str) -> Result<Decimal, Fail> {
        let unit = self.cx.unit.as_ref().ok_or_else(|| Fail::Stop("курсов валют у расчёта нет".into()))?;
        let d = &self.cx.dir;
        let other = if at == &d.buy_on { &d.sell_on } else { &d.buy_on };
        let k = unit.rates.ratio(at, cur).or_else(|no| unit.rates.ratio(other, cur).map_err(|_| no));
        k.map(|x| x.unwrap_or(Decimal::ONE)).map_err(|no| Fail::Stop(no.to_string()))
    }

    /// Обмен всей суммы: остаток меньше шага дальше не едет, но и не потерян. Ошибки: как у ret.
    async fn swap(&mut self, core: &Core, x: &Swap) -> Result<(), Fail> {
        let (kind, got, rest) = match &x.how {
            How::Pair { base, cash, buy, rules } => {
                let (got, rest) = self.on_pair(core, x, (base, cash, *buy), rules).await?;
                (CostKind::SwapCex, got, rest)
            }
            How::Wallet(asset) => {
                let venue = super::dex_account::venue_dir(&core.inner.deps, &self.cx.dir, &x.at).await?;
                let door = super::ask::Ask::of_coin(venue.as_ref(), asset.clone(), &Cash::Base, None);
                let q = told(x, door.price_own(Side::Sell, self.sum).await)?;
                deep(x, &q, self.sum)?;
                self.costs.extend(q.costs.iter().filter(|c| !c.in_price).cloned());
                (CostKind::SwapDex, self.sum * q.avg_price, Decimal::ZERO)
            }
        };
        let lost = (self.sum - rest) * self.k(&x.at, &x.give)? - got * self.k(&x.at, &x.take)?;
        self.costs.push(Cost::new(kind, lost.max(Decimal::ZERO), self.cx.quote[0].clone(), false));
        self.sum = got;
        Ok(())
    }

    /// Обмен парой биржи. Возвращает: получено нетто, остаток отдаваемой валюты. Ошибки: как у ret.
    async fn on_pair(&mut self, core: &Core, x: &Swap, pair: (&str, &Cash, bool), rules: &SpotPairState) -> Result<(Decimal, Decimal), Fail> {
        let (base, cash, buy) = pair;
        let gw = core.inner.deps.gw.get(&x.at).await.map_err(|e| Fail::Stop(format!("{}: {}", x.at.0, e.message)))?;
        let on = Asset { chain: None, ticker: base.to_string(), contract: None };
        let door = super::ask::Ask::of_coin(gw.as_ref(), on, cash, None);
        let floor = |q: Decimal| ((q / rules.step_size).floor() * rules.step_size).normalize();
        let side = if buy { Side::Buy } else { Side::Sell };
        let mut qty = floor(self.sum);
        if buy {
            // Сколько базовой купим на всю сумму с комиссией: цена и ставка — из ответа на близкий объём.
            let probe = told(x, door.price_own(side, qty.max(rules.step_size)).await)?;
            let paid = probe.qty * probe.avg_price;
            if paid <= Decimal::ZERO {
                return Err(Fail::Stop(format!("{}: цены нет", what(x))));
            }
            qty = floor(self.sum / (probe.avg_price * (Decimal::ONE + fee_in(&probe, &x.give) / paid)));
        }
        if qty <= Decimal::ZERO || rules.min_qty.is_some_and(|min| qty < min) {
            return Err(Fail::TooSmall(format!("{}: {qty} {base} меньше минимума ордера", what(x))));
        }
        let mut q = told(x, door.price_own(side, qty).await)?;
        let spent = |q: &Quote, qty: Decimal| if buy { qty * q.avg_price + fee_in(q, &x.give) } else { qty + fee_in(q, &x.give) };
        // На полном объёме цена могла стать хуже: сверх денег сделки не меняем.
        while spent(&q, qty) > self.sum && qty > rules.step_size {
            qty = floor(qty * self.sum / spent(&q, qty)).min(qty - rules.step_size);
            q = told(x, door.price_own(side, qty).await)?;
        }
        deep(x, &q, qty)?;
        let paid = qty * q.avg_price;
        if let Some(min) = rules.min_notional.filter(|min| paid < *min) {
            return Err(Fail::TooSmall(format!("{}: сумма {} меньше минимума ордера {min}", what(x), paid.round_dp(4))));
        }
        let over = |max: Option<Decimal>, x: Decimal| max.is_some_and(|max| !max.is_zero() && x > max);
        if over(rules.max_qty, qty) || over(rules.max_notional, paid) {
            return Err(Fail::TooLarge(format!("{}: больше наибольшего ордера", what(x))));
        }
        // Комиссия монетой скидки названа суммой в валюте пары, третьей монетой — в ней самой: своей строкой, цену найдёт convert.rs.
        let third = |c: &&Cost| !c.in_price && (c.paid_in.is_some() || (c.asset != x.give && c.asset != x.take));
        for c in q.costs.iter().filter(third) {
            let mut c = Cost { kind: CostKind::SwapCex, paid_in: None, ..c.clone() };
            if c.asset == x.give || c.asset == x.take {
                c.amount *= self.k(&x.at, &c.asset)?;
                c.asset.clone_from(&self.cx.quote[0]);
            }
            self.costs.push(c);
        }
        let got = if buy { qty } else { paid } - fee_in(&q, &x.take);
        Ok((got, self.sum - spent(&q, qty)))
    }
}
