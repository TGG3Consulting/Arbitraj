//! Файл: core/cash_route.rs
//! Что делает: решение 770, раздел 5.1 проекта — какой валютой R и какими обменами вернётся выручка сделки. Считается до сделки и только по памяти ядра:
//! запросов, записей и ожиданий нет.
//! - Кандидаты R — деньги биржи направления (quotes.rs known); у биржа ↔ биржа — общие для обеих.
//! - R годится, если адрес известен, биржа продажи её выводит, биржа покупки принимает, есть K и каждая нужная пара обмена: до вывода — на бирже продажи,
//!   после прихода — на бирже покупки или на кошельке DEX (пул через промежуточные монеты). Обменов не больше двух: по одному с каждой стороны.
//! - Порядок — меньше обменов; дальше цену на сумму плана даёт cash_route_cost.rs. Не годится ни один R — направления нет, причина — по каждому R.
//! - Есть прямой маршрут (без обмена) — путь через кошелёк DEX не считается: лишних котировок DEX у обычной сделки нет. Пока обмен не включён, при прямом
//!   маршруте не считается ни один путь с обменом (keep).
//! - Продажа на DEX — за саму R: за D или за другую, если она в промежуточных монетах сети (К9), — тогда обмена на DEX нет вовсе. Валют продажи несколько —
//!   cash_route_sale.rs.
//! - attach — маршрут в окончательный план: тот самый, чья цена в него вошла (cash_route_final.rs), второго выбора нет.
//! - unready — замок до пакета П7.5 (LOCKED): план, у которого есть деньги не в валюте сети, сделкой не становится — ни с обменом, ни без него.
//!
//! find зовётся, только если список валют задан хоть у одной биржи направления (applies): без списка расчёт прежний.
//! Кто вызывает: dirctx.rs (find), cash_route_final.rs (attach), profit.rs (note, noted), size_topup.rs (noted), candidates.rs, deal_cash.rs, refit.rs, buy_replan.rs (unready). От чего
//! зависит: quotes.rs, registry_chains.rs (адрес), net_ready.rs (строка сети биржи), market_read.rs (пара и стакан обмена), intermediate.rs, cash_unit.rs (K).
//! Настройки: venue.quote_list, venue.quote_asset, venue.book_stale_ms, venue.networks_stale_s, dex.intermediate_enabled, dex.intermediate_tokens — чтение.

use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{Asset, Cash, ChainId, CoinNetworkInfo, Direction, OwnPx, Side, Unit, VenueId};
use crate::gateway::events::SpotPairState;
use crate::notify::human::venue as name;
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::cash_route_cost::Wallet;
use super::costs::Calc;
use super::costs_types::{CashPlan, OwnPlan};
use super::dirctx::DirCtx;
use super::engine::Core;

/// Один обмен валют маршрута.
#[derive(Debug, Clone, Serialize)]
pub struct Swap {
    pub at: VenueId,
    pub give: String,
    pub take: String,
    pub how: How,
}

/// Где и как меняем.
#[derive(Debug, Clone, Serialize)]
pub enum How {
    /// Парой биржи: базовая валюта, валюта пары, покупаем базовую (нет — продаём), правила пары.
    Pair {
        base: String,
        cash: Cash,
        buy: bool,
        #[serde(skip)]
        rules: Box<SpotPairState>,
    },
    /// На кошельке DEX: продаём токен `give` за валюту сети.
    Wallet(Asset),
}

/// Маршрут возврата выручки: обмен до вывода → перевод R → обмен после прихода.
#[derive(Debug, Clone, Serialize)]
pub struct Route {
    /// Валюта перевода R — с адресом и сетью.
    pub asset: Asset,
    /// Имя сети R у биржи, которая её выводит (продажа на DEX — которая принимает).
    pub net: String,
    /// Строка сети R у биржи продажи: комиссия, минимум и максимум вывода, в R. None — уходит с кошелька DEX.
    #[serde(skip)]
    pub out: Option<CoinNetworkInfo>,
    /// Строка сети R у биржи покупки: минимум депозита. None — приходит на кошелёк DEX.
    #[serde(skip)]
    pub into: Option<CoinNetworkInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Swap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Swap>,
    /// За что продаём монету на DEX, если не за валюту сети: сама R с адресом. Base — за валюту сети или продаёт биржа.
    #[serde(skip_serializing_if = "Cash::is_base")]
    pub sold: Cash,
    /// План — докупка: деньги поедут вместе с группой, фиксированную часть заплатила она (cash_route_cost.rs). Ставит окончательный расчёт.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

impl Route {
    /// Обмены по порядку. Ошибок нет.
    pub fn swaps(&self) -> impl Iterator<Item = &Swap> {
        self.before.iter().chain(&self.after)
    }

    /// Прямой: обменов нет. Ошибок нет.
    pub fn straight(&self) -> bool {
        self.swaps().next().is_none()
    }

    /// Есть ли обмен на кошельке DEX. Ошибок нет.
    pub(super) fn on_wallet(&self) -> bool {
        self.swaps().any(|x| matches!(x.how, How::Wallet(_)))
    }
}

/// Какие из годных маршрутов считать. Прямой есть — путь через кошелёк DEX не нужен (котировка DEX стоит времени), а при замке `locked` — и любой обмен: план с
/// ним сделкой не станет. Прямой с продажей на DEX за валюту сети есть — другие валюты продажи не считаются вовсе: у обычной сделки лишних котировок нет.
/// Ошибок нет.
pub fn keep(mut all: Vec<Route>, locked: bool) -> Vec<Route> {
    if all.iter().any(|r| r.straight() && r.sold.is_base()) {
        all.retain(|r| r.sold.is_base());
    }
    if all.iter().any(Route::straight) {
        all.retain(|r| r.straight() || !(locked || r.on_wallet()));
    }
    all
}

/// Маршруты одного расчёта.
pub struct Routes {
    /// Маршруты основной валюты продажи: по ней идёт подбор объёма.
    pub all: Vec<Route>,
    /// Маршруты других валют продажи на DEX, по валютам: считаются один раз на найденном объёме (cash_route_sale.rs).
    pub other: Vec<Vec<Route>>,
    /// Котировка обмена на кошельке — одна на расчёт (cash_route_cost.rs).
    pub(super) wallet: Wallet,
}

impl Routes {
    /// Принимает: маршруты (find) или один маршрут плана. Ошибок нет.
    pub fn of(all: Vec<Route>) -> Routes {
        let mut groups = super::cash_route_sale::split(all).into_iter();
        Routes { all: groups.next().unwrap_or_default(), other: groups.collect(), wallet: Wallet::wide() }
    }

    /// Валюты продажи на DEX: основная — первой. Ошибок нет.
    pub(super) fn sells(&self) -> impl Iterator<Item = &Cash> {
        self.all.first().into_iter().chain(self.other.iter().filter_map(|g| g.first())).map(|r| &r.sold)
    }

    /// Основная валюта продажи. Ошибок нет.
    pub(super) fn sold(&self) -> &Cash {
        self.sells().next().unwrap_or(&Cash::Base)
    }
}

/// Обмена выручки и сделок с деньгами не в валюте сети бот ещё не делает. Снимает пакет П7.5 — вместе с executor.rs `locked`.
pub const LOCKED: bool = true;

/// Деньги направления: валюта покупки, валюта продажи, валюта сети D и сеть денег сделки.
pub struct Money<'a> {
    pub buy: &'a str,
    pub sell: &'a str,
    pub d: &'a str,
    pub chain: Option<&'a ChainId>,
}

/// Задан ли список валют хоть у одной биржи направления: только тогда у него есть маршрут. Ошибок нет.
pub fn applies(s: &crate::settings::store::Store, dir: &Direction) -> bool {
    [&dir.buy_on, &dir.sell_on].into_iter().any(|v| venue_quotes::is_set(s, &v.0))
}

/// Валюты пар направления: DEX — валюта сети, биржа — по подписи пары. Ошибки: основная валюта не задана; у площадки DEX она не валюта сети — цена обмена
/// читалась бы в другой валюте.
pub(super) fn names(core: &Core, s: &crate::settings::store::Store, dir: &Direction, d: &str) -> Result<(String, String), String> {
    let of = |v: &VenueId, cash: &Cash| {
        let cur = venue_quotes::name(s, At { venue: Some(&v.0), coin: None }, cash).map_err(|e| e.message)?;
        if cur != d && super::daily_venue::is_dex(core, &v.0) {
            return Err(format!("валюта площадки {} (venue.quote_asset) — {cur}, а не валюта сети {d}", v.0));
        }
        Ok(cur)
    };
    Ok((of(&dir.buy_on, &dir.buy_cash)?, of(&dir.sell_on, &dir.sell_cash)?))
}

/// Сеть вывода R у биржи продажи для контекста (О14): комиссия, минимум и максимум — в валюте сети. Маршрутов несколько — с самой низкой комиссией: отсев
/// (bound_in_parts.rs) вычитает её из верхней границы прибыли, и дороже настоящей она быть не может. None — продажа на DEX. Ошибок нет.
pub(super) fn out_in_net(routes: &Routes, unit: &Unit) -> Option<CoinNetworkInfo> {
    let rows = routes.all.iter().filter_map(|r| {
        let i = r.out.as_ref()?;
        let k = unit.rates.ratio(&i.venue, &i.asset.ticker).ok()?;
        let x = |sum: Option<Decimal>| sum.map(|sum| k.map_or(sum, |k| sum * k));
        let asset = Asset { ticker: unit.d().to_string(), ..i.asset.clone() };
        Some(CoinNetworkInfo { asset, withdraw_fee: x(i.withdraw_fee), withdraw_min: x(i.withdraw_min), withdraw_max: x(i.withdraw_max), ..i.clone() })
    });
    rows.min_by_key(|i| (i.withdraw_fee.is_none(), i.withdraw_fee))
}

/// Почему план не станет сделкой, пока стоит замок LOCKED: у него есть деньги не в валюте сети — выручка осталась бы не там или не в той валюте, а предпроверка
/// и ордер в чужой валюте — пакеты П4.4 и П6.2. None — все деньги плана в валюте сети. Ошибок нет.
pub fn unready(plan: &Calc) -> Option<String> {
    let c = plan.cash.as_ref().filter(|_| LOCKED)?;
    let route = c.route.as_deref();
    let steps: Vec<String> = route.into_iter().flat_map(Route::swaps).map(|x| format!("{} → {} на {}", x.give, x.take, name(&x.at.0))).collect();
    if !steps.is_empty() {
        return Some(format!("обмен выручки ещё не включён: возврат требует {} (решение 770)", steps.join(", ")));
    }
    let d = &plan.direction;
    let sides = [(&d.buy_on, &d.buy_cash), (&d.sell_on, &d.sell_cash)];
    let mut other: Vec<&str> = sides.into_iter().filter_map(|(v, cash)| c.unit.name(v, cash).ok()).chain(route.map(|r| r.asset.ticker.as_str())).collect();
    other.retain(|cur| *cur != c.unit.d());
    other.dedup();
    Some(match other.as_slice() {
        [] => "пара не к основной валюте биржи ещё не подключена (решение 770)".into(),
        all => format!("сделка с деньгами в {} ещё не подключена: валюта сети — {} (решение 770)", all.join(" и "), c.unit.d()),
    })
}

/// Маршрут `route`, чья цена вошла в окончательный план, — в сам план (Calc.cash). Маршрут прямой и в валюте сети — план прежний. Плана денег у расчёта нет (валюты
/// пар и есть валюта сети, а возврат — в обход), — он создаётся с теми же границами; `sell_worst` — худшая цена продажи этого расчёта. Ошибок нет.
pub(super) fn attach(cx: &DirCtx, plan: &mut Calc, route: Route, sell_worst: OwnPx) {
    let Some(unit) = &cx.unit else { return };
    if plan.cash.is_none() {
        if route.straight() && route.asset.ticker == unit.d() {
            return;
        }
        let own = OwnPlan { buy_worst: plan.own_buy_worst(), spend_max: plan.spend_max, spend_fee: plan.spend_fee, sell_worst };
        plan.cash = Some(Box::new(CashPlan { own, route: None, unit: unit.clone() }));
    }
    if let Some(c) = plan.cash.as_mut() {
        c.route = Some(Box::new(route));
    }
}

/// Оговорка к плану: биржа покупки не сообщила минимум депозита валюты возврата — он не проверен, как и у возврата USDT без списка валют. None — проверен или
/// не нужен. Принимает: контекст, план. Ошибок нет.
pub(super) fn note(cx: &DirCtx, plan: &Calc) -> Option<String> {
    let routes = cx.cash.as_ref()?;
    let kept = plan.cash.as_ref().and_then(|c| c.route.as_deref());
    let r = kept.or_else(|| routes.all.iter().find(|r| r.straight()))?;
    let i = r.into.as_ref().filter(|i| i.deposit_min.is_none())?;
    Some(format!("; {}: минимальный депозит {} неизвестен — возврат по нему не проверен", name(&i.venue.0), i.asset.ticker))
}

/// Та же оговорка — в текст уже собранного плана (быстрый пересчёт предпроверки, добор объёма). Списка валют нет — план прежний. Ошибок нет.
pub(super) fn noted(cx: &DirCtx, plan: &mut Calc) {
    if let Some(note) = note(cx, plan)
        && let Some(size) = plan.size.as_mut()
    {
        size.why.push_str(&note);
    }
}

/// Что делает: годные маршруты возврата, которые стоит считать (keep), меньше обменов — раньше. Принимает: ядро, направление, его деньги, курсы расчёта. Ошибки: текст — почему не годится
/// ни одна валюта, по каждой.
pub fn find(core: &Core, dir: &Direction, m: &Money, unit: &Unit) -> Result<Vec<Route>, String> {
    seek(core, dir, m, unit).map_err(|no| no.why)
}

/// Чего не хватает маршруту.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Lack {
    /// Появится само: свежий стакан, K, свежий справочник.
    Soon,
    /// Адреса валюты: его ставит пересборка справочника.
    Address,
    /// Пары нет, сеть закрыта, настройка не та.
    Closed,
    /// Сумма мала: после обмена дойдёт меньше минимума депозита. Ждать нечего.
    Little,
}

/// Почему маршрута нет и чего ждать.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct No {
    pub why: String,
    pub lack: Lack,
}

impl No {
    pub(super) fn soon(why: impl Into<String>) -> No {
        No { why: why.into(), lack: Lack::Soon }
    }
}

impl No {
    /// Курса нет: появится сам или без человека не будет — то же, что решила задача K (cash_rate_job.rs). Ошибок нет.
    pub(super) fn rate(core: &Core, no: &super::cash_unit::NoRate) -> No {
        let lack = if core.inner.cash_rates.needs_person(no) { Lack::Closed } else { Lack::Soon };
        No { why: no.to_string(), lack }
    }
}

impl From<String> for No {
    fn from(why: String) -> Self {
        No { why, lack: Lack::Closed }
    }
}

impl From<&str> for No {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

impl std::fmt::Display for No {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// То же, с ответом, чего ждать: валют несколько — то, что появится скорее. Ошибки: как у find.
pub(super) fn seek(core: &Core, dir: &Direction, m: &Money, unit: &Unit) -> Result<Vec<Route>, No> {
    let dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
    let (from_dex, to_dex) = (dex(&dir.sell_on), dex(&dir.buy_on));
    let mut all = match (from_dex, to_dex) {
        (true, _) => super::quotes::known(core, &dir.buy_on),
        (_, true) => super::quotes::known(core, &dir.sell_on),
        _ => {
            let there = super::quotes::known(core, &dir.buy_on);
            super::quotes::known(core, &dir.sell_on).into_iter().filter(|c| there.contains(c)).collect()
        }
    };
    // Валюта сети и валюты пары — первыми: их причина отказа человеку ближе.
    all.sort_by_key(|c| (c != m.d, c != m.sell && c != m.buy));
    let (mut good, mut bad, mut lack) = (vec![], vec![], Lack::Closed);
    for cur in all {
        match one(core, dir, m, unit, &cur, (from_dex, to_dex)) {
            Ok(r) => good.push(r),
            Err(no) => {
                lack = lack.min(no.lack);
                bad.push(format!("{cur} — {no}"));
            }
        }
    }
    if good.is_empty() {
        let net = m.chain.map_or("по умолчанию".to_string(), |c| c.0.clone());
        let why = if bad.is_empty() { "общих валют у бирж нет".into() } else { bad.join("; ") };
        return Err(No { why: format!("выручку не вернуть {} → {} (сеть {net}): {why}", name(&dir.sell_on.0), name(&dir.buy_on.0)), lack });
    }
    good.sort_by_key(|r| r.swaps().count());
    Ok(keep(good, LOCKED))
}

/// Маршрут одной этой валюты, что бы ни было с другими: с кошелька DEX едет та, что получена. Ошибки: чем она не годится.
pub(super) fn only(core: &Core, dir: &Direction, m: &Money, unit: &Unit, cur: &str) -> Result<Route, No> {
    let dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
    one(core, dir, m, unit, cur, (dex(&dir.sell_on), dex(&dir.buy_on)))
}

/// Маршрут через одну валюту. Ошибки: чем она не годится.
fn one(core: &Core, dir: &Direction, m: &Money, unit: &Unit, cur: &str, (from_dex, to_dex): (bool, bool)) -> Result<Route, No> {
    let contract = super::registry_chains::cash_of(core, m.chain, cur).map_err(|why| No { why, lack: Lack::Address })?;
    let asset = Asset { chain: m.chain.cloned(), ticker: cur.to_string(), contract: Some(contract) };
    let (sell, buy) = (&dir.sell_on, &dir.buy_on);
    let sold = if from_dex && cur != m.d {
        known_mid(core, sell, &asset).map_err(|fix| format!("продажа на DEX за {cur}: {fix}"))?;
        Cash::Token(Box::new((cur.into(), contract)))
    } else {
        Cash::Base
    };
    let row = |v: &VenueId, out: bool| -> Result<CoinNetworkInfo, No> {
        unit.rates.ratio(v, cur).map_err(|no| No::rate(core, &no))?;
        // Причина называет биржу: у биржа ↔ биржа иначе не понять, какая из двух отказала.
        let named = |e: String| if e.contains(&v.0) { e } else { format!("{}: {e}", v.0) };
        let i = super::net_ready::cash_row(core, v, &asset, out).map_err(named)?;
        super::dirctx_venue::fresh(core, &i).map_err(|why| {
            // Срок не задан — справочник сам свежим не станет: нужен человек.
            let at = At { venue: Some(&v.0), coin: None };
            let set = core.inner.deps.settings.integer("venue.networks_stale_s", at).is_ok();
            if set { No::soon(why) } else { No::from(why) }
        })?;
        Ok(i)
    };
    let out = (!from_dex).then(|| row(sell, true)).transpose()?;
    let into = (!to_dex).then(|| row(buy, false)).transpose()?;
    let before = (!from_dex && m.sell != cur).then(|| pair_now(core, sell, m.sell, cur)).transpose()?;
    let after = match to_dex {
        true if cur != m.d => Some(on_wallet(core, buy, &asset, m.d)?),
        false if cur != m.buy => Some(pair_now(core, buy, cur, m.buy)?),
        _ => None,
    };
    let net = out.as_ref().or(into.as_ref()).map(|i| i.network.clone()).unwrap_or_default();
    Ok(Route { asset, net, out, into, before, after, sold, shared: false })
}

/// Пара, которой биржа меняет одну валюту на другую.
pub(super) struct Traded<'m> {
    pub base: &'m str,
    pub cash: Cash,
    /// Покупаем базовую (нет — продаём).
    pub buy: bool,
    pub rules: &'m SpotPairState,
}

/// Почему обменять нельзя.
pub(super) enum NoPair {
    /// Справочник пар биржи с этими валютами ещё не прочитан: ответа нет.
    Unread,
    /// Биржа ответила: такой пары у неё нет.
    Gone,
    /// Пара есть, но сейчас не торгуется.
    Closed(String),
}

impl std::fmt::Display for NoPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unread | Self::Gone => "пары у биржи нет",
            Self::Closed(why) => why,
        })
    }
}

/// Какая из двух сторон пары есть у биржи и торгуется через API. Принимает: рынок, биржу, её основную валюту, что отдаём и что берём. Ошибки: NoPair.
pub(super) fn traded<'m>(m: &'m super::market_state::MarketState, v: &VenueId, main: &str, (give, take): (&'m str, &'m str)) -> Result<Traded<'m>, NoPair> {
    let sides = [(give, take, false), (take, give, true)];
    let found = sides.into_iter().find_map(|(base, quote, buy)| {
        let cash = venue_quotes::label(main, quote);
        let rules = m.pair(v, base, &cash)?;
        Some((Traded { base, cash, buy, rules }, quote))
    });
    let Some((x, quote)) = found else {
        let asked = |t: &str| t == main || m.listed(v, t);
        return Err(if asked(give) && asked(take) { NoPair::Gone } else { NoPair::Unread });
    };
    let p = x.rules;
    if !p.online || !(if x.buy { p.api_buy } else { p.api_sell }) || p.step_size <= Decimal::ZERO {
        return Err(NoPair::Closed(format!("торги парой {}/{quote} через API закрыты", x.base)));
    }
    match &p.order_block {
        Some(why) => Err(NoPair::Closed(why.clone())),
        None => Ok(x),
    }
}

/// Пара обмена биржи — какая из двух сторон есть: торгуется, доступна через API, стакан в памяти свежий. Ошибки: чего нет.
pub(super) fn on_pair(core: &Core, v: &VenueId, give: &str, take: &str) -> Result<Swap, String> {
    pair_now(core, v, give, take).map_err(|no| no.why)
}

/// То же, с ответом, чего ждать: стакан и непрочитанный справочник пар появятся сами. Ошибки: как у on_pair.
fn pair_now(core: &Core, v: &VenueId, give: &str, take: &str) -> Result<Swap, No> {
    let s = &core.inner.deps.settings;
    let at = At { venue: Some(&v.0), coin: None };
    let main = venue_quotes::base(s, at).map_err(|e| e.message)?;
    let stale = s.integer("venue.book_stale_ms", at).map_err(|e| e.message)?;
    let what = format!("обмен {give} → {take} на {}", name(&v.0));
    let m = crate::market_rd!(core.inner.market);
    let Traded { base, cash, buy, rules } = traded(&m, v, &main, (give, take)).map_err(|no| {
        let lack = if matches!(no, NoPair::Unread) { Lack::Soon } else { Lack::Closed };
        No { why: format!("{what}: {no}"), lack }
    })?;
    let quote = if buy { give } else { take };
    let rules = Box::new(rules.clone());
    let book = super::ask::own_book(&m, v, base, &cash).ok_or_else(|| No::soon(format!("{what}: стакана {base}/{quote} нет")))?;
    let now = chrono::Utc::now().timestamp_millis();
    let quiet = m.quiet_until(v, base, &cash).is_some_and(|until| until > now);
    if !quiet && now - book.at().timestamp_millis() > stale as i64 {
        return Err(No::soon(format!("{what}: стакан {base}/{quote} старше {stale} мс")));
    }
    if book.best(if buy { Side::Buy } else { Side::Sell }).is_none() {
        return Err(No::soon(format!("{what}: стакан {base}/{quote} пуст")));
    }
    Ok(Swap { at: v.clone(), give: give.into(), take: take.into(), how: How::Pair { base: base.into(), cash, buy, rules } })
}

/// Обмен R на валюту сети кошельком DEX: пулы монеты читаются, только если она — в промежуточных (К9). Ошибки: что настроить.
pub(super) fn on_wallet(core: &Core, dex: &VenueId, asset: &Asset, d: &str) -> Result<Swap, String> {
    known_mid(core, dex, asset).map_err(|fix| format!("обмен {} → {d} на кошельке: {fix}", asset.ticker))?;
    Ok(Swap { at: dex.clone(), give: asset.ticker.clone(), take: d.into(), how: How::Wallet(asset.clone()) })
}

/// Валюта — в промежуточных монетах сети: её пулы читаются, налог проверен. Ошибки: что настроить.
pub(super) fn known_mid(core: &Core, dex: &VenueId, asset: &Asset) -> Result<(), String> {
    use super::intermediate::Intermediate as I;
    let known = matches!(super::intermediate::read(&core.inner.deps.settings, dex), I::On(list) if asset.contract.is_some_and(|a| list.contains(&a)));
    if !known {
        return Err(format!("добавьте {} в промежуточные монеты сети (dex.intermediate_tokens)", asset.ticker));
    }
    Ok(())
}
