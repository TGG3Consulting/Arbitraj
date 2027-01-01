//! Файл: core/sell_for.rs
//! Что делает: решение 770, П7.2, часть 3 — за что DEX продаёт монету сделки, чей план — продажа за валюту возврата R (Deal.cash.dex_out), а не за валюту сети D:
//! - обычно — только за R: вопрос к DEX один, D не спрашивают;
//! - пути, глубины, курса за R нет или самой R нет в промежуточных монетах — за D. Общий сбой (узел, срок, лимит) — ошибка, как раньше: D упала бы так же;
//! - ордер отклонён до отправки — котируются обе, рядом (choose). Домой доедет только одна — она. R по этой цене уже отклоняли, а D после возврата проходит порог той же продажи — D сразу
//!   (владелец: сделка делается, пока прибыль выше порога); не проходит — ждём другой цены R. Маршрут R не исполнился (проба откатилась, пути нет) — D при любой цене R, пока не отказали и
//!   ей. Отказа по этим ценам нет ни у одной — та, что выгоднее вместе с возвратом домой; поровну — R;
//! - отказаны обе — ждём новой цены любой (sell_fresh.rs): без неё ордера за R и за D не чередуются (урок ETH 04.12);
//! - исход неизвестен — второй продажи нет: отказом это не считается.
//!
//! Выручка D отдаётся наружу уже за вычетом пути домой (обмен там — лишняя затрата, которой в плане не было): её сравнивают с порогом, от неё считают чаевые. Путь считает
//! cash_return_way.rs home_way, только из памяти; не посчитать — выручка как есть, и строка хронологии это говорит. У отдельной сделки группы возврат вычтет own_return, здесь — нет.
//! План сделки не меняется: выручка за D едет своим маршрутом (cash_return_way.rs choose), за R — по плану. Память — только в процессе: после перезапуска снова R.
//! Кто вызывает: trade_ops.rs (deal_quote), sell.rs, sell_fresh.rs, manual_outcome.rs, deal_cash/fact.rs (sold_at). От чего зависит: trade_ops.rs (quote_in), cash_return_way.rs, manual_price.rs,
//! worst.rs. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{Cash, Quote, RawQuote, Remeasure, Side, TradeResult};
use crate::gateway::errors::ErrorCode;

use super::cash_return_way::Home;
use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;

/// За что сделка продаёт сейчас и что уже отказано.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SaleFor {
    /// Ордер — за валюту сети вместо R плана.
    pub net: bool,
    /// Наименьшая чистая выручка, при которой решили продавать (порог последней продажи). None — порога у неё не было: «итог не ниже нуля».
    least: Option<Decimal>,
    refused: Vec<Refused>,
}

/// Последний отказ ордера за одну из двух валют.
#[derive(Debug, Clone, PartialEq)]
struct Refused {
    net: bool,
    /// Худшая цена отказанного ордера, в его валюте.
    worst: Option<Decimal>,
    /// Отказ — по цене: повтор ждёт другой. Иначе маршрут не исполнился.
    price: bool,
}

/// Можно ли продавать за валюту сейчас; меньше — лучше.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Free,
    /// Маршрут не исполнился, но цена с тех пор другая.
    Broken,
    /// Отказ при этой же цене.
    Held,
}

impl SaleFor {
    fn state(&self, net: bool, worst: Option<Decimal>) -> State {
        match self.refused.iter().find(|x| x.net == net) {
            Some(x) if x.worst == worst => State::Held,
            Some(x) if !x.price => State::Broken,
            _ => State::Free,
        }
    }

    /// Отказ этой валюты — не по цене. Ошибок нет.
    fn broken(&self, net: bool) -> bool {
        self.refused.iter().any(|x| x.net == net && !x.price)
    }
}

/// Чистая выручка в валюте сети, котировка и стакан (trade_ops.rs deal_quote).
pub(super) type Got = (Decimal, Quote, Option<super::exec_book::Book>);

/// Отказ котировки. `no_way` — дело в самой валюте: пути, глубины или курса нет.
pub(super) struct Miss {
    pub e: OpError,
    pub no_way: bool,
}

impl From<OpError> for Miss {
    fn from(e: OpError) -> Self {
        Self { e, no_way: false }
    }
}

impl From<String> for Miss {
    fn from(e: String) -> Self {
        OpError::from(e).into()
    }
}

/// Сделка с продажей на DEX за R: её валюта R. Ошибок нет.
fn planned(deal: &Deal) -> Option<Cash> {
    Some(super::deal_cash::planned(deal)).filter(|c| matches!(c, Cash::Token(_)))
}

/// За что заплатят по этой котировке. Ошибок нет.
pub(super) fn paid(q: &Quote) -> Cash {
    q.raw.as_ref().map_or(Cash::Base, |r| r.cash.clone())
}

/// Заплатят валютой сети, а не R. Ошибок нет.
fn in_net(q: &Quote) -> bool {
    !matches!(paid(q), Cash::Token(_))
}

fn name(c: &Cash) -> &str {
    if let Cash::Token(x) = c { &x.0 } else { "" }
}

/// Котировка продажи такой сделки (шапка). Принимает: ядро, сделку, R. Ошибки: продать нельзя ни за R, ни за D — обе причины; сбой — как у котировки R.
pub(super) async fn quote(core: &Core, deal: &Deal, r: &Cash) -> Result<Got, OpError> {
    let d = deal.cash.as_ref().map_or("валюту сети", |c| c.unit.as_str());
    let neither = |no: OpError, e: OpError| {
        let message = format!("{}; за {d}: {}", no.message, e.message);
        OpError { message, ..no }
    };
    if deal.sale_for.refused.is_empty() {
        let no = match Box::pin(super::trade_ops::quote_in(core, deal, r)).await {
            Ok(got) => return Ok(got),
            Err(no) if !no.no_way => return Err(no.e),
            Err(no) => no.e,
        };
        return match Box::pin(super::trade_ops::quote_in(core, deal, &Cash::Base)).await {
            Ok(got) => {
                let way = Box::pin(home(core, deal, &got)).await;
                Ok(net(core, deal, got, &way, format!("за {} не продать: {no}", name(r))))
            }
            Err(e) => Err(neither(no, e.e)),
        };
    }
    // Рядом, а не по очереди: срок один на обе.
    let both = futures_util::future::join(
        Box::pin(super::trade_ops::quote_in(core, deal, r)),
        Box::pin(super::trade_ops::quote_in(core, deal, &Cash::Base)),
    );
    match both.await {
        (Ok(a), Ok(b)) => Ok(Box::pin(choose(core, deal, name(r), a, b)).await),
        (Ok(a), Err(_)) => Ok(a),
        // Сбой, а не отказ самой валюты: как и без отказов, за D из-за него не продают.
        (Err(no), Ok(_)) if !no.no_way => Err(no.e),
        (Err(no), Ok(b)) => {
            let way = Box::pin(home(core, deal, &b)).await;
            Ok(net(core, deal, b, &way, format!("за {} не продать: {}", name(r), no.e)))
        }
        (Err(no), Err(e)) => Err(neither(no.e, e.e)),
    }
}

/// За R (`a`, её тикер `r`) или за D (`b`). Ошибок нет.
async fn choose(core: &Core, deal: &Deal, r: &str, a: Got, b: Got) -> Got {
    let (at_a, at_b) = (Box::pin(home(core, deal, &a)).await, Box::pin(home(core, deal, &b)).await);
    let mine = &deal.sale_for;
    // Домой доедет только одна. Но R, чей маршрут не исполняется, продать нельзя вовсе.
    match (&at_a, &at_b) {
        (Home::NoWay(_), Home::NoWay(_)) => {}
        (_, Home::NoWay(_)) if !mine.broken(false) => return a,
        (Home::NoWay(why), _) if !mine.broken(true) => {
            let why = format!("{r} домой не уедет: {why}");
            return net(core, deal, b, &at_b, why);
        }
        _ => {}
    }
    let (held_a, held_b) = (mine.state(false, worst(core, deal, &a.1).await), mine.state(true, worst(core, deal, &b.1).await));
    let left = |got: &Got, way: &Home| if let Home::Costs(cost) = way { got.0 - cost } else { got.0 };
    let (x, y) = (left(&a, &at_a), left(&b, &at_b));
    let passes = |left: Decimal| mine.least.map_or_else(|| super::sell::profitable(deal, left), |least| left >= least);
    let show = |v: Decimal| v.round_dp(4).normalize();
    let (first, why) = if held_a == held_b {
        // Сравнивать можно одинаково посчитанное.
        let known = matches!((&at_a, &at_b), (Home::Costs(_), Home::Costs(_)));
        let (x, y, what) = if known { (x, y, "с возвратом выйдет") } else { (a.0, b.0, "выручка") };
        (x >= y, format!("{what} {} против {}", show(y), show(x)))
    } else if held_b < held_a {
        // R отклонили по этой цене: D — только если она проходит порог, иначе ждём другой цены R. Не исполнился маршрут — ждать нечего.
        let wait = held_a == State::Held && !mine.broken(false) && !passes(y);
        let why = if mine.broken(false) { format!("ордер за {r} не исполнился") } else { format!("ордер за {r} отклонён по этой цене, а {} порог проходит", show(y)) };
        (wait, why)
    } else {
        // То же наоборот: D отклонили по её цене, а R порога не проходит.
        (!(held_b == State::Held && !mine.broken(true) && !passes(x)), String::new())
    };
    if first { a } else { net(core, deal, b, &at_b, why) }
}

/// Продажа за валюту сети: выручка — за вычетом пути домой, в котировке — почему не R. Ошибок нет.
fn net(core: &Core, deal: &Deal, got: Got, way: &Home, why: String) -> Got {
    let (sum, mut q, book) = got;
    let unit = deal.cash.as_ref().map_or(String::new(), |c| c.unit.clone());
    let (sum, tail) = match way {
        // Возврат отдельной сделки группы вычитает own_return (sell_turn_fresh.rs settled).
        Home::Costs(cost) if super::manual_price::needs_individual_return(core, deal) => (sum, format!("; обмен и путь домой — {} {unit}", cost.round_dp(4).normalize())),
        Home::Costs(cost) => (sum - cost, format!("; обмен и путь домой — {} {unit}, в решении учтены", cost.round_dp(4).normalize())),
        Home::NoWay(no) => (sum, format!("; домой она сама не уедет: {no}")),
        Home::Unknown => (sum, "; затраты возврата сейчас не посчитать, решали по выручке".to_string()),
    };
    let raw = RawQuote {
        cash: Cash::Base,
        avg_price: q.avg_price,
        cur: unit,
        costs: q.costs.clone(),
        unit: super::cash_rate::unit_of_deal(core, deal),
        why: Some(format!("{why}{tail}")),
    };
    q.raw = Some(Box::new(raw));
    (sum, q, book)
}

/// Доедет ли выручка домой и во что это обойдётся. Возврат выключен — она остаётся здесь, затрат нет. Ошибок нет.
async fn home(core: &Core, deal: &Deal, got: &Got) -> Home {
    use super::deal_cash::Goes;
    let goes = deal.cash.as_ref().and_then(|c| c.goes);
    if goes == Some(Goes::Off) {
        return Home::Costs(Decimal::ZERO);
    }
    // Домой — на кошелёк DEX: обмен пришедшего идёт через его пулы, а газ — третья монета: это не память.
    if goes != Some(Goes::Route) || super::daily_venue::is_dex(core, &deal.direction.buy_on.0) {
        return Home::Unknown;
    }
    let Ok((Some(cur), sum)) = super::manual_price::sold_cash(core, deal, &got.1, super::relay_part::qty(deal)) else { return Home::Unknown };
    super::cash_return_way::home_way(core, deal, &deal.at, (&cur, sum)).await
}

/// Худшая цена ордера DEX по котировке — в валюте, за которую продаём. None — не посчитать. Ошибок нет.
pub(super) async fn worst(core: &Core, deal: &Deal, q: &Quote) -> Option<Decimal> {
    let w = super::worst::worst_order(core, &deal.at, deal.held_asset(), &paid(q), Side::Sell, deal.qty, q.own_price().get()).await.ok()?;
    Some(w.price.get())
}

/// Отклонён ли уже ордер за эту валюту по этой цене. None — памяти по валютам у сделки нет. Ошибок нет.
pub(super) fn same(deal: &Deal, q: &Quote, worst: Decimal) -> Option<bool> {
    (!deal.sale_for.refused.is_empty()).then(|| deal.sale_for.state(in_net(q), Some(worst)) == State::Held)
}

/// Решили продавать по этой котировке: ордер, его пара и отметка — за ту же валюту. Принимает: сделку, котировку, границу пере-замера (порог, в валюте сети) и чистую выручку, по которым
/// решили. Ошибок нет.
pub(super) fn take(deal: &mut Deal, q: &Quote, floor: Option<&Remeasure>, value: Option<Decimal>) {
    if planned(deal).is_none() {
        return;
    }
    // Граница — для выхода до затрат; затраты те же, что в котировке.
    let costs = value.map_or(Decimal::ZERO, |v| deal.qty * q.avg_price - v);
    deal.sale_for.least = floor.map(|f| f.floor - costs);
    deal.sale_for.net = in_net(q);
}

/// Строка хронологии: ордер за валюту сети вместо R, и почему. None — продавали по плану. Ошибок нет.
pub(super) fn note(deal: &Deal, q: &Quote) -> Option<String> {
    let r = planned(deal).filter(|_| deal.sale_for.net)?;
    let why = q.raw.as_ref().and_then(|r| r.why.as_ref()).map(|w| format!(": {w}")).unwrap_or_default();
    Some(format!("Продажа за {}, а не за {}, как в плане{why}", deal.cash.as_ref()?.unit, name(&r)))
}

/// То же человеку, в итог его кнопки: она продаёт без порога, а в вопросе была цена за R. Пусто — продали по плану. Ошибок нет.
pub(super) fn told(deal: &Deal, r: &TradeResult) -> String {
    let plan = planned(deal).filter(|_| !matches!(r.request.cash, Cash::Token(_)));
    let (Some(plan), Some(cash)) = (plan, &deal.cash) else { return String::new() };
    format!("; продано за {}, а не за {}, как в плане: цена {} {}", cash.unit, name(&plan), crate::notify::human::qty(r.avg_price), cash.unit)
}

/// Ордер отклонён до отправки: память отказа его валюты. Сбой, лимит, остановленная очередь и неизвестный исход о валюте не говорят. Принимает: сделку, ошибку, худшую цену ордера.
/// Ошибок нет.
pub(super) fn refused(deal: &mut Deal, e: &OpError, worst: Option<Decimal>) {
    if planned(deal).is_none() {
        return;
    }
    let net = std::mem::take(&mut deal.sale_for.net);
    if e.sent || !matches!(e.code, Some(ErrorCode::QuoteMismatch | ErrorCode::NoRoute | ErrorCode::SwapReverted)) {
        return;
    }
    let all = &mut deal.sale_for.refused;
    all.retain(|x| x.net != net);
    // Другую валюту отклонили по цене: без новой цены вернуться к ней нельзя — повтор ждёт и теперь.
    if deal.refused_worst.is_none() && all.iter().any(|x| x.price) {
        deal.refused_worst = Some(worst.unwrap_or_default());
    }
    all.push(Refused { net, worst, price: e.code == Some(ErrorCode::QuoteMismatch) });
}

/// Ордер исполнен: отказ этой валюты забыт; продали за R — снова обычный порядок. Остаток судят за ту валюту, за которую продали. Ошибок нет.
pub(super) fn sold(deal: &mut Deal, cash: &Cash) {
    if planned(deal).is_none() {
        return;
    }
    let net = !matches!(cash, Cash::Token(_));
    deal.sale_for.net = net;
    deal.sale_for.refused.retain(|x| net && !x.net);
}

#[cfg(test)]
#[path = "sell_for_tests.rs"]
mod tests;
