//! Файл: core/sell_for.rs
//! Что делает: решение 770, П7.2, часть 3 — за что DEX продаёт монету сделки, чей план — продажа за валюту возврата R (Deal.cash.dex_out), а не за валюту сети D:
//! - обычно — только за R: вопрос к DEX один, D не спрашивают;
//! - пути, глубины, курса за R нет или самой R нет в промежуточных монетах — за D. Общий сбой (узел, срок, лимит) — ошибка, как раньше: D упала бы так же;
//! - ордер отклонён до отправки — котируются обе, рядом, и выбирает choose: сначала — что доедет домой, потом — отказы и порог той же продажи, потом — что выгоднее с возвратом. Таблица
//!   случаев — у choose. Главное в ней: отказанная по цене R уступает D, которая проходит порог (владелец: сделка делается, пока прибыль выше порога), иначе ждём другой цены R;
//! - отказаны обе — ждём новой цены любой (sell_fresh.rs): без неё ордера за R и за D не чередуются (урок ETH 04.12);
//! - исход неизвестен — второй продажи нет: отказом это не считается.
//!
//! Выручка D отдаётся наружу уже за вычетом пути домой (обмен там — лишняя затрата, которой в плане не было): её сравнивают с порогом, от неё считают чаевые. Путь считает
//! cash_return_way.rs home_way, только из памяти; не посчитать — выручка как есть, и строка хронологии это говорит. У отдельной сделки группы возврат вычтет own_return, здесь — нет.
//! План сделки не меняется: выручка за D едет своим маршрутом (cash_return_way.rs choose), за R — по плану. Память — только в процессе: после перезапуска снова R.
//! Кто вызывает: trade_ops.rs (deal_quote), sell.rs, sell_fresh.rs, manual_outcome.rs, deal_cash/fact.rs (sold_at). От чего зависит: trade_ops.rs (quote_in), cash_return_way.rs, manual_price.rs,
//! worst.rs. Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Cash, SaleLeast, Quote, RawQuote, Remeasure, Side, TradeResult, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::gateway::sell_probe::{Bound, plain};

use super::cash_return_way::Home;
use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;

/// За что сделка продаёт сейчас и что уже отказано. Память — в куче и только у сделки, которой есть что помнить: сделка едет по пути продажи по значению, и каждый её байт ложится на стек.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SaleFor(Option<Box<Memory>>);

static EMPTY: Memory = Memory { pair: None, denied: Vec::new(), button: false, net: false, value: None, limit: Limit::Profit, stays: None, refused: Vec::new(), real: Real { plan: None, net: None } };

impl std::ops::Deref for SaleFor {
    type Target = Memory;
    fn deref(&self) -> &Memory {
        self.0.as_deref().unwrap_or(&EMPTY)
    }
}

impl std::ops::DerefMut for SaleFor {
    fn deref_mut(&mut self) -> &mut Memory {
        self.0.get_or_insert_default()
    }
}

/// Сама память (SaleFor).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Memory {
    /// Биржа: ордер идёт не в свою пару сделки, а в эту (sell_pair.rs). Пишет каждый ордер заново, исполненный — стирает.
    pub pair: Option<(VenueId, Cash)>,
    /// Другие пары, в которых биржа отклонила ордер этой сделки, и её ответ: в них больше не продаём. Новое нажатие кнопки стирает: отклонит снова — продадим в своей, а запрета навсегда нет.
    denied: Vec<(VenueId, Cash, String)>,
    /// Продаёт кнопка человека (who): память — её, а не автоматики.
    button: bool,
    /// Ордер — за валюту сети вместо R плана.
    pub net: bool,
    /// Чистая выручка последней котировки, по которой решали (valued).
    value: Option<Decimal>,
    limit: Limit,
    /// Кнопке: выручка за R останется на кошельке DEX (STAYS).
    stays: Option<String>,
    refused: Vec<Refused>,
    /// Доли выхода, по которым отказали ордерам этого нажатия (ended): следующее число человеку — от них.
    pub(super) real: Real,
}

/// Порог последней продажи — по нему судят вторую валюту.
#[derive(Debug, Clone, Default, PartialEq)]
enum Limit {
    /// Порога у ордера не было: итог сделки не ниже нуля.
    #[default]
    Profit,
    /// Чистая выручка не меньше этой.
    Least(Decimal),
    /// Кнопка человека: порога нет. Вторая валюта — не хуже худшей цены, по которой продал бы отказанный ордер за R: сколько он выручил бы. None — ещё не посчитано: вторую не берут.
    Any(Option<Floor>),
    /// Кнопка по показанной цене (shown_net.rs): за R не продать, и человек согласился на валюту сети не хуже этого — выручка по худшей цене ордера и её путь домой. Отказ за R предела не меняет.
    /// Цена — этой площадки: монету перегнали — на новой предела нет (who).
    /// `plan` — согласился он на R, хотя её ордер уже не прошёл: за валюту сети в это нажатие не продают.
    Shown { at: VenueId, floor: Floor, way: Option<Decimal>, stays: bool, plan: bool },
}

/// Предел кнопки: выручка ордера по его худшей цене и затраты вне цены, на столько монет. Продали часть — у остатка выручка меньше во столько же раз, а затраты свои и те же: газ не делится.
#[derive(Debug, Clone, PartialEq)]
struct Floor {
    gross: Decimal,
    costs: Decimal,
    qty: Decimal,
}

impl Floor {
    /// Сколько должно остаться от продажи `qty` монет. Ошибок нет.
    fn at(&self, qty: Decimal) -> Decimal {
        (self.gross * qty).checked_div(self.qty).unwrap_or(self.gross) - self.costs
    }
}

/// Последний отказ ордера за одну из двух валют.
#[derive(Debug, Clone, PartialEq)]
struct Refused {
    net: bool,
    /// Худшая цена отказанного ордера, в его валюте.
    worst: Option<Decimal>,
    /// Отказ — по цене: повтор ждёт другой. Иначе маршрут не исполнился.
    price: bool,
    /// Ордер был на часть монет (relay_part.rs): на сколько. None — на все.
    part: Option<Decimal>,
}

/// Можно ли продавать за валюту сейчас; меньше — лучше.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Free,
    /// Маршрут не исполнился, но цена с тех пор другая.
    Moved,
    /// Отказ при этой же цене.
    Same,
}

impl Limit {
    /// Порог ли это кнопки человека. Ошибок нет.
    fn button(&self) -> bool {
        matches!(self, Limit::Any(_) | Limit::Shown { .. })
    }
}

impl Memory {
    /// Отклоняла ли биржа ордер этой сделки в паре. Ошибок нет.
    pub(super) fn denied(&self, at: &VenueId, cash: &Cash) -> bool {
        self.denied.iter().any(|(v, c, _)| v == at && c == cash)
    }

    fn state(&self, net: bool, worst: Option<Decimal>) -> State {
        match self.refused.iter().find(|x| x.net == net) {
            Some(x) if x.worst == worst => State::Same,
            Some(x) if !x.price => State::Moved,
            _ => State::Free,
        }
    }

    /// Последний отказанный ордер был на часть монет: на сколько. None — на все или отказов нет. Ошибок нет.
    pub(super) fn part(&self) -> Option<Decimal> {
        self.refused.last()?.part
    }

    /// Отказ этой валюты — не по цене: маршрут не исполнился. Ошибок нет.
    fn broken(&self, net: bool) -> bool {
        self.refused.iter().any(|x| x.net == net && !x.price)
    }
}

/// Слова о выручке за R, которой домой пути нет: по ним told узнаёт, что сказать человеку и после удачной продажи.
const STAYS: &str = "домой сама не уедет и останется на кошельке DEX";

/// Одна из двух валют в выборе.
struct Choice<'a> {
    net: bool,
    way: &'a Home,
    state: State,
    broken: bool,
    /// Останется после пути домой; пути не посчитать или его нет — вся выручка.
    left: Decimal,
}

/// Чистая выручка в валюте сети, котировка и стакан (trade_ops.rs deal_quote).
pub type Got = (Decimal, Quote, Option<super::exec_book::Book>);

/// Ответ deal_quote: коробка с типом dyn.
pub type Ask<'a> = Pin<Box<dyn Future<Output = Result<Got, OpError>> + Send + 'a>>;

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

/// Пара, в которой посчитана котировка продажи сделки: своя или другая (sell_pair.rs). Валюта пары — сама валюта сети: перевода не было, и её называет метка котировки. Снимка валют
/// нет — своя. Ошибок нет.
pub(super) fn pair(deal: &Deal, q: &Quote) -> Cash {
    if deal.cash.is_none() {
        return super::deal_cash::planned(deal);
    }
    q.raw.as_ref().map_or(&q.cash, |r| &r.cash).clone()
}

/// Одна ли это пара там, где монета лежит: основная валюта, названная тикером, — та же (основная — из снимка сделки). Ошибок нет.
pub(super) fn one_pair(deal: &Deal, a: &Cash, b: &Cash) -> bool {
    let name = |x| deal.cash.as_ref()?.name(&deal.at, x).ok();
    super::coin_ride::same_pair(a, b) || name(a).is_some_and(|x| name(b) == Some(x))
}

/// Ордер биржи идёт в пару котировки: её узнают отметка ордера, правила и запрос (sold_at). DEX — ничего: там решает take. Ошибок нет.
pub fn head_for(deal: &mut Deal, q: &Quote) {
    let own = super::deal_cash::planned(deal);
    let other = Some(pair(deal, q)).filter(|cash| !one_pair(deal, cash, &own)).map(|cash| (deal.at.clone(), cash));
    if deal.sale_for.pair != other {
        deal.sale_for.pair = other;
    }
}

/// Ордера в другой паре больше нет. Ошибок нет.
fn forget(deal: &mut Deal) {
    if deal.sale_for.pair.is_some() {
        deal.sale_for.pair = None;
    }
}

/// Заплатят валютой сети, а не R. Ошибок нет.
fn in_net(q: &Quote) -> bool {
    !matches!(paid(q), Cash::Token(_))
}

fn name(c: &Cash) -> &str {
    if let Cash::Token(x) = c { &x.0 } else { "" }
}

/// Тикер валюты сети. Ошибок нет.
fn unit(deal: &Deal) -> &str {
    deal.cash.as_ref().map_or("валюту сети", |c| c.unit.as_str())
}

/// Продать нельзя ни за R, ни за D: обе причины. «Не настроено» — только если так ответили обе: иначе другая ответит позже, и останавливать сделку рано. Ошибок нет.
fn neither(deal: &Deal, no: OpError, e: OpError) -> OpError {
    let message = format!("{}; за {}: {}", no.message, unit(deal), e.message);
    let set = |e: &OpError| e.code == Some(ErrorCode::NotConfigured);
    if set(&no) && !set(&e) { OpError { message, ..e } } else { OpError { message, ..no } }
}

/// Котировка продажи такой сделки (шапка). Ответ — коробкой с типом dyn: путь продажи глубок, и вложенные типы не должны расти. Принимает: ядро, сделку, R. Ошибки: продать нельзя ни за R,
/// ни за D — обе причины; сбой — как у котировки R.
pub(super) fn quote<'a>(core: &'a Core, deal: &'a Deal, r: Cash) -> Ask<'a> {
    Box::pin(async move {
        match &deal.sale_for.limit {
            Limit::Shown { plan: true, at, .. } if *at == deal.at => chosen(core, deal, &r).await,
            Limit::Shown { at, .. } if *at == deal.at => agreed(core, deal, &r).await,
            _ if deal.sale_for.refused.is_empty() => first(core, deal, &r).await,
            _ => again(core, deal, &r).await,
        }
    })
}

/// Отказов не было: за R, а нет пути — за D. Ошибки: как у quote.
async fn first(core: &Core, deal: &Deal, r: &Cash) -> Result<Got, OpError> {
    let ask = |c: &Cash| Box::pin(super::trade_ops::quote_in(core, deal, c.clone()));
    let no = match ask(r).await {
        Ok(got) => return Ok(got),
        Err(no) if !no.no_way => return Err(no.e),
        Err(no) => no,
    };
    match ask(&Cash::Base).await {
        Ok(got) => {
            let way = home(core, deal, &got).await;
            only(core, deal, name(r), no, got, &way)
        }
        Err(e) => Err(neither(deal, no.e, e.e)),
    }
}

/// Почему за R не продать, хотя цена есть: домой не уедет; маршрут её ордера не исполнился — при любой цене; ордер отклонён по этой самой цене. У отказанного ордера — и сколько вышло бы по котировке:
/// человек сравнит. None — продать можно. Ошибок нет.
async fn barred(core: &Core, deal: &Deal, r: &Cash, a: &Got, way: &Home) -> Option<String> {
    let (had, r) = (&deal.sale_for, name(r));
    let sum = || format!("по котировке вышло бы {}", crate::notify::human::amount(left(a, way), unit(deal)));
    match way {
        Home::NoWay(no) => Some(format!("{r} домой не уедет: {no}")),
        _ if had.broken(false) => Some(format!("ордер за {r} не исполнился, {}", sum())),
        _ if had.state(false, worst(core, deal, &a.1).await) == State::Same => Some(format!("ордер за {r} по этой цене отклонён, {}", sum())),
        _ => None,
    }
}

/// Человек выбрал R, хотя её ордер уже не прошёл: только она и не хуже показанного. Ошибки: R не котируется, подешевела или домой теперь не уедет.
async fn chosen(core: &Core, deal: &Deal, r: &Cash) -> Result<Got, OpError> {
    let a = match Box::pin(super::trade_ops::quote_in(core, deal, r.clone())).await {
        Ok(a) => a,
        Err(no) => return Err(OpError { message: format!("за {} не продать: {}", name(r), no.e.message), ..no.e }),
    };
    let way = home(core, deal, &a).await;
    let sum = left(&a, &way);
    super::shown_net::way(core, deal, &way);
    match &way {
        Home::NoWay(no) => Err(OpError::from(format!("{} домой не уедет: {no}", name(r)))),
        _ if enough(core, deal, sum) => {
            super::shown_net::owes(core, deal, &way);
            Ok(a)
        }
        _ => Err(OpError::from(below(name(r), sum, LESS))),
    }
}

/// Проходит ли выручка `sum`, уже без пути домой, показанную цену. Ошибок нет.
fn enough(core: &Core, deal: &Deal, sum: Decimal) -> bool {
    super::shown_net::least(core, deal, super::relay_part::qty(deal)).is_some_and(|least| sum >= least)
}

/// Человек видел цену за валюту сети и согласился на неё (Limit::Shown). Проходят обе — берут ту, что выгоднее после дороги, пока ордер D не отказан: дороже она тогда только
/// по котировке (отказан или путь посчитан у одной — R, как в плане); R — только если она снова продаётся (barred). Ошибки: не проходит ни одна или D теперь останется на кошельке, а человеку этого не говорили, — обе причины, с нынешними ценами.
async fn agreed(core: &Core, deal: &Deal, r: &Cash) -> Result<Got, OpError> {
    let Limit::Shown { way: told, stays, .. } = deal.sale_for.limit else { return first(core, deal, r).await };
    let ask = |c: &Cash| Box::pin(super::trade_ops::quote_in(core, deal, c.clone()));
    let (a, b) = futures_util::future::join(ask(r), ask(&Cash::Base)).await;
    // Путь D — до выбора: от него зависит сам предел остатка (least_at).
    let way_b = match &b {
        Ok(b) => home(core, deal, b).await,
        Err(_) => Home::Unknown,
    };
    // Сейчас не посчитать — берут тот, что показали.
    let way_b = if let (Home::Unknown, Some(cost)) = (&way_b, told) { Home::Costs(cost) } else { way_b };
    super::shown_net::way(core, deal, &way_b);
    let a = match a {
        Ok(a) => {
            let way = home(core, deal, &a).await;
            let sum = left(&a, &way);
            match barred(core, deal, r, &a, &way).await {
                Some(why) => Err(OpError::from(why)),
                None if enough(core, deal, sum) => Ok((a, way, sum)),
                None => Err(OpError::from(below(name(r), sum, LESS))),
            }
        }
        Err(no) => Err(OpError { message: format!("за {} не продать: {}", name(r), no.e.message), ..no.e }),
    };
    let b = match b {
        Ok(b) => {
            let sum = left(&b, &way_b);
            match &way_b {
                Home::NoWay(no) if !stays => Err(OpError::from(format!("{} домой сама не уедет: {no}; этого не показывали", unit(deal)))),
                _ if enough(core, deal, sum) => Ok((b, sum)),
                _ => Err(OpError::from(below(unit(deal), sum, LESS))),
            }
        }
        // Её отказ — целиком: код второй ошибки тоже важен (neither).
        Err(e) => match a {
            Err(no) => return Err(neither(deal, no, e.e)),
            Ok(_) => Err(e.e),
        },
    };
    let why = match (a, b) {
        (Ok((a, way, sum)), b) => {
            let like = matches!((&way, &way_b), (Home::Costs(_), Home::Costs(_)) | (Home::Unknown, Home::Unknown)) && !deal.sale_for.refused.iter().any(|x| x.net);
            match b {
                Ok((b, other)) if like && other > sum => return Ok(net_owed(core, deal, b, &way_b, format!("с возвратом выйдет {} против {}", other.round_dp(4).normalize(), sum.round_dp(4).normalize()))),
                _ => {
                    super::shown_net::owes(core, deal, &way);
                    return Ok(a);
                }
            }
        }
        (Err(no), Ok((b, _))) => return Ok(net_owed(core, deal, b, &way_b, no.message)),
        (Err(no), Err(e)) => OpError { message: format!("{}; {}", no.message, e.message), ..no },
    };
    Err(why)
}

/// Продажа за валюту сети по показанной цене. Путь домой из её выручки вычитает net, а у отдельной сделки группы — никто: тогда его помнит граница ордера. Ошибок нет.
fn net_owed(core: &Core, deal: &Deal, got: Got, way: &Home, why: String) -> Got {
    let apart = super::manual_price::needs_individual_return(core, deal);
    super::shown_net::owes(core, deal, if apart { way } else { &Home::Unknown });
    net(core, deal, got, way, why)
}

/// Какую долю выхода модели дали на деле пробы прошлых ордеров этой кнопки, у каждой валюты своя. None — пробы не было.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Real {
    /// За валюту возврата.
    pub plan: Option<Decimal>,
    /// За валюту сети.
    pub net: Option<Decimal>,
}

/// Что показать человеку, когда за R не продать: продажу за валюту сети по худшей цене ордера, её путь домой и почему не R. Сбой R на час — None; R продаётся (barred) — тоже, но если человек уже
/// соглашался на показанную цену, обе показывают и тогда. Выход модели — с долей, по которой отказали прошлым ордерам. Третьим — сама R, если она котируется и доедет домой: выбирает человек. Котировок две, ордеров нет. Ошибок нет: не котируется и валюта сети — None.
pub(super) async fn offer(core: &Core, deal: &Deal) -> Option<(SaleLeast, String, Option<SaleLeast>)> {
    let real = deal.sale_for.real;
    let r = planned(deal)?;
    let ask = |c: &Cash| Box::pin(super::trade_ops::quote_in(core, deal, c.clone()));
    let (why, plan) = match ask(&r).await {
        Err(no) if no.no_way => (format!("за {} не продать: {}", name(&r), no.e.message), None),
        Err(_) => return None,
        Ok(got) => {
            let way = home(core, deal, &got).await;
            let sum = left(&got, &way);
            match barred(core, deal, &r, &got, &way).await {
                Some(why) => (why, shown(core, deal, &got, &way, real.plan).await.filter(|x| !x.stays)),
                // Соглашались на цену, а продажи не вышло: снова обе.
                None if matches!(deal.sale_for.limit, Limit::Shown { .. }) => {
                    let why = format!("за {} по котировке вышло бы {}", name(&r), crate::notify::human::amount(sum, unit(deal)));
                    (why, shown(core, deal, &got, &way, real.plan).await)
                }
                None => return None,
            }
        }
    };
    let got = ask(&Cash::Base).await.ok()?;
    let way = home(core, deal, &got).await;
    Some((shown(core, deal, &got, &way, real.net).await?, why, plan.map(|x| SaleLeast { plan: true, ..x })))
}

/// Только R — её выбрал человек: предел этой продажи. Ошибки: R не котируется или домой не уедет.
pub(super) async fn offer_plan(core: &Core, deal: &Deal) -> Result<SaleLeast, String> {
    let r = planned(deal).ok_or("сделка продаёт за одну валюту")?;
    let got = Box::pin(super::trade_ops::quote_in(core, deal, r.clone())).await.map_err(|no| format!("за {} не продать: {}", name(&r), no.e.message))?;
    let way = home(core, deal, &got).await;
    if let Home::NoWay(no) = &way {
        return Err(format!("{} домой не уедет: {no}", name(&r)));
    }
    let x = shown(core, deal, &got, &way, deal.sale_for.real.plan).await.ok_or("худшую цену ордера не посчитать")?;
    Ok(SaleLeast { plan: true, ..x })
}

/// Предел продажи по этой котировке: выручка по худшей цене ордера, затраты и путь домой. `real` — доля (Memory.real). None — худшую цену не посчитать. Ошибок нет.
async fn shown(core: &Core, deal: &Deal, got: &Got, way: &Home, real: Option<Decimal>) -> Option<SaleLeast> {
    let (qty, part) = (super::relay_part::qty(deal), worst(core, deal, &got.1).await?.checked_div(got.1.own_price().get())?);
    let sum = qty * got.1.avg_price;
    Some(SaleLeast {
        at: deal.at.clone(),
        qty,
        gross: sum * part * real.unwrap_or(Decimal::ONE),
        costs: sum - got.0,
        way: if let Home::Costs(cost) = way { Some(*cost) } else { None },
        stays: matches!(way, Home::NoWay(_)),
        plan: false,
    })
}

/// Подходит ли число команды `net` к сделке, какой она стала: продают там же и за R по плану. Ошибки: сделка уже другая — продажи нет, человеку — обновить.
pub(super) fn fits(deal: &Deal, net: Option<&SaleLeast>) -> Result<(), String> {
    if net.is_none_or(|x| x.at == deal.at && planned(deal).is_some()) {
        return Ok(());
    }
    Err(format!("Сделка {} изменилась, пока вы решали: показанная цена к ней уже не относится. Обновите и нажмите ещё раз — ничего не продано.", deal.id))
}

/// Кнопка нажата: прежние отказы и пороги забыты — начинают с цены за R. По показанной цене `net` — она и есть порог, а отказы помнят: из-за отказа R показывали D, а после отказа D её котировке не верят (agreed). Выбрали саму R — забывают
/// и их. Доли проб забывают всегда: они уже в числе команды. Число к сделке не подходит — его отклоняет fits, раньше. Ошибок нет.
pub(super) fn agree(core: &Core, deal: &mut Deal, net: Option<&SaleLeast>) {
    super::shown_net::pressed(core, deal);
    let had = std::mem::take(&mut deal.sale_for);
    let Some(x) = net.filter(|x| x.at == deal.at && planned(deal).is_some()) else { return };
    let floor = Floor { gross: x.gross, costs: x.costs, qty: x.qty };
    (deal.sale_for.button, deal.sale_for.limit) = (true, Limit::Shown { at: x.at.clone(), floor, way: x.way, stays: x.stays, plan: x.plan });
    if !x.plan {
        deal.sale_for.refused.clone_from(&had.refused);
    }
}

/// Сколько должно остаться после дороги от продажи `qty` монет кнопкой по показанной цене. Показанное количество — с показанным путём домой; у остатка и у части путь свой,
/// нынешний (`way`), но не больше показанного. None — продают не по ней или
/// монета уже на другой площадке. Ошибок нет.
pub(super) fn least_at(deal: &Deal, qty: Decimal, way: Option<Decimal>) -> Option<Decimal> {
    let Limit::Shown { at, floor, way: told, .. } = &deal.sale_for.limit else { return None };
    let cost = told.map_or(Decimal::ZERO, |told| way.filter(|_| qty < floor.qty).map_or(told, |way| way.min(told)));
    (*at == deal.at).then(|| floor.at(qty) - cost)
}

/// Ордер уже отклоняли: обе рядом, а не по очереди — срок один. Ошибки: как у quote.
async fn again(core: &Core, deal: &Deal, r: &Cash) -> Result<Got, OpError> {
    let ask = |c: &Cash| Box::pin(super::trade_ops::quote_in(core, deal, c.clone()));
    let (a, b) = futures_util::future::join(ask(r), ask(&Cash::Base)).await;
    match (a, b) {
        (Ok(a), Ok(b)) => Ok(choose(core, deal, name(r), a, b).await),
        (Ok(a), Err(_)) => Ok(a),
        (Err(no), Ok(b)) => {
            let way = home(core, deal, &b).await;
            only(core, deal, name(r), no, b, &way)
        }
        (Err(no), Err(e)) => Err(neither(deal, no.e, e.e)),
    }
}

/// Котировки R (`r`) нет, есть только D. Возвращает: продажу за D либо отказ R:
///
/// | R | Кто продаёт | Ответ |
/// |---|---|---|
/// | сбой: ответит позже | любой | D, если проходит порог последней продажи и доедет домой; иначе отказ |
/// | пути нет | автоматика | D: её порог проверит сама продажа |
/// | пути нет | кнопка | D, если не хуже худшей цены отказанного ордера за R; иначе отказ с ценой D |
/// | пути нет, R не настроена | кнопка, за R ещё не отказывали | отказ: сравнить не с чем. Цену D человеку покажут, и продаст следующее нажатие (shown_net.rs) |
fn only(core: &Core, deal: &Deal, r: &str, no: Miss, d: Got, way: &Home) -> Result<Got, OpError> {
    let (limit, sum) = (&deal.sale_for.limit, left(&d, way));
    let pass = passes(deal, true, sum, None);
    let sells = match (no.no_way, limit) {
        (false, _) => pass && !matches!(way, Home::NoWay(_)),
        (true, Limit::Any(_) | Limit::Shown { .. }) => pass,
        (true, _) => true,
    };
    let Miss { mut e, .. } = no;
    if sells {
        return Ok(net(core, deal, d, way, format!("за {r} не продать: {e}")));
    }
    if limit.button() {
        e.message = format!("за {r} не продать: {}; {}", e.message, lower(deal, sum));
    }
    Err(e)
}

const LESS: &str = "ниже показанного";

/// Сколько сейчас останется от продажи за валюту `cur` и чем это плохо. Ошибок нет.
fn below(cur: &str, sum: Decimal, why: &str) -> String {
    format!("за {cur} сейчас {} — {why}", sum.round_dp(4).normalize())
}

/// Почему кнопке не дали D: цена и с чем её сравнили. Ошибок нет.
fn lower(deal: &Deal, sum: Decimal) -> String {
    below(unit(deal), sum, if matches!(deal.sale_for.limit, Limit::Any(None)) { "сравнить не с чем" } else { LESS })
}

/// Останется после пути домой. Ошибок нет.
fn left(got: &Got, way: &Home) -> Decimal {
    if let Home::Costs(cost) = way { got.0 - cost } else { got.0 }
}

/// Проходит ли выручка `left` порог последней продажи. Кнопка порога не знает: валюта сети не хуже худшей цены отказанного ордера за R, тоже после его пути домой (`r` — его затраты). Ошибок нет.
fn passes(deal: &Deal, net: bool, left: Decimal, r: Option<Decimal>) -> bool {
    match &deal.sale_for.limit {
        Limit::Profit => super::sell::profitable(deal, left),
        Limit::Least(least) => left >= *least,
        Limit::Any(floor) => !net || floor.as_ref().is_some_and(|x| left >= x.at(super::relay_part::qty(deal)) - r.unwrap_or_default()),
        // Здесь — только с другой площадки (quote): её число этой не предел, и валюту сети без показанной цены кнопка не берёт.
        Limit::Shown { .. } => !net,
    }
}

/// За R (`a`, её тикер `r`) или за D (`b`). Сверху вниз, первое подходящее; «валюта» и «другая» — в обе стороны одинаково:
///
/// | Валюта | Другая | Берётся |
/// |---|---|---|
/// | домой не доедет | доедет; маршрут её исполнялся — или нет, но цена новая и проходит порог | другая; у кнопки D — если не хуже худшей цены отказанного ордера за R, иначе R, и человеку сказано, что она останется на кошельке |
/// | отказов нет или цена новая | отказ по цене, цена та же | валюта, если проходит порог; иначе другая: ждём её цену |
/// | отказов нет или цена новая | маршрут не исполнился, цена та же | валюта; у кнопки — если D не хуже худшей цены отказанного ордера за R |
/// | отказов нет | маршрут не исполнился, цена новая | валюта, если проходит порог или другая его не проходит; иначе другая |
/// | поровну (отказов нет; обе по новой цене; обе по той же) | | путь домой посчитан у обеих — выгоднее с ним; ни у одной — по выручке; у одной — R, если проходит порог, иначе D, если проходит |
///
/// Поровну во всём — R. Ошибок нет.
async fn choose(core: &Core, deal: &Deal, r: &str, a: Got, b: Got) -> Got {
    let (way_a, way_b) = (home(core, deal, &a).await, home(core, deal, &b).await);
    let (had, worst_a, worst_b) = (&deal.sale_for, worst(core, deal, &a.1).await, worst(core, deal, &b.1).await);
    let x = Choice { net: false, way: &way_a, state: had.state(false, worst_a), broken: had.broken(false), left: left(&a, &way_a) };
    let y = Choice { net: true, way: &way_b, state: had.state(true, worst_b), broken: had.broken(true), left: left(&b, &way_b) };
    let (first, why) = pick(deal, r, (&x, a.0), (&y, b.0));
    if !first {
        return net(core, deal, b, &way_b, why.unwrap_or_default());
    }
    let (sum, mut q, book) = a;
    if let Some(raw) = q.raw.as_mut() {
        raw.why = why;
    }
    (sum, q, book)
}

/// Таблица choose. Принимает: сделку, тикер R, обе валюты с их выручкой. Возвращает: продавать ли за R; за D — почему; за R — что сказать нажавшему кнопку: почему не за D (explained) и что
/// выручка останется на кошельке (told). Ошибок нет.
fn pick(deal: &Deal, r: &str, x: (&Choice, Decimal), y: (&Choice, Decimal)) -> (bool, Option<String>) {
    let (first, why) = table(deal, r, x, y);
    match x.0.way {
        Home::NoWay(no) if first && deal.sale_for.limit.button() => {
            let stays = format!("{r} {STAYS}: {no}");
            (true, Some(why.map_or(stays.clone(), |why| format!("{why}; {stays}"))))
        }
        _ => (first, why),
    }
}

/// Сама таблица (pick). Ошибок нет.
fn table(deal: &Deal, r: &str, (x, sum_x): (&Choice, Decimal), (y, sum_y): (&Choice, Decimal)) -> (bool, Option<String>) {
    let stays = |c: &Choice| matches!(c.way, Home::NoWay(_));
    let cost = |c: &Choice| if let Home::Costs(cost) = c.way { Some(*cost) } else { None };
    let pass = |c: &Choice| passes(deal, c.net, c.left, cost(x));
    let show = |v: Decimal| v.round_dp(4).normalize();
    let button = deal.sale_for.limit.button();
    let runs = |c: &Choice| !c.broken || (c.state == State::Moved && pass(c));
    if stays(y) && !stays(x) && runs(x) {
        return (true, None);
    }
    if let (Home::NoWay(why), false, true) = (x.way, stays(y), runs(y)) {
        if button && !pass(y) {
            return (true, Some(lower(deal, y.left)));
        }
        return (false, Some(format!("{r} домой не уедет: {why}")));
    }
    // `to` — валюта, которой уступают: у другой отказ хуже.
    let gives = |to: &Choice, other: &Choice| match (other.state, other.broken) {
        (State::Same, false) => pass(to),
        // Человек соглашался на показанную цену за R, а не на любую: у кнопки предел — и здесь.
        (State::Same, true) => pass(to) || !button,
        _ => pass(to) || !pass(other),
    };
    if x.state > y.state {
        if gives(y, x) {
            let why = if x.broken { format!("ордер за {r} не исполнился") } else { format!("ордер за {r} отклонён по этой цене, а {} порог проходит", show(y.left)) };
            return (false, Some(why));
        }
        // Кнопке отказывают — человеку видно, почему не за валюту сети.
        let what = if x.broken { "маршрут не исполняется" } else { "цена отклонена" };
        let less = || format!("за {r} {what}, а {}", lower(deal, y.left));
        return (true, button.then(less));
    }
    if x.state < y.state {
        let first = gives(x, y);
        return (first, (!first).then(|| format!("за {r} порог не проходит: {}", show(x.left))));
    }
    let (first, why) = match (cost(x), cost(y)) {
        (Some(_), Some(_)) => (x.left >= y.left, format!("с возвратом выйдет {} против {}", show(y.left), show(x.left))),
        (None, None) => (sum_x >= sum_y, format!("выручка {} против {}", show(sum_y), show(sum_x))),
        // Путь домой посчитан у одной: выручки так не сравнить — план, если он проходит порог.
        _ => (pass(x) || !pass(y), format!("за {r} порог не проходит: {}", show(x.left))),
    };
    (first, (!first).then_some(why))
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
        home: None,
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
    (!deal.sale_for.refused.is_empty()).then(|| deal.sale_for.state(in_net(q), Some(worst)) == State::Same)
}

/// Чистая выручка котировки, по которой решили продавать по рынку: `take` возьмёт из неё затраты продажи. Ошибок нет.
pub(super) fn valued(deal: &mut Deal, value: Decimal) {
    let value = planned(deal).map(|_| value);
    if deal.sale_for.value != value {
        deal.sale_for.value = value;
    }
}

/// Решили продавать по этой котировке: ордер, его пара и отметка — за ту же валюту. Принимает: сделку, котировку, границу пере-замера (порог, в валюте сети) и чистую выручку, по которой
/// решили (None — она названа в valued), кнопка ли это человека: у неё порога нет. Ошибок нет.
pub(super) fn take(deal: &mut Deal, q: &Quote, floor: Option<&Remeasure>, value: Option<Decimal>, button: bool) {
    head_for(deal, q);
    if planned(deal).is_none() {
        return;
    }
    let gross = deal.qty * q.avg_price;
    let value = value.or(deal.sale_for.value).unwrap_or(gross);
    deal.sale_for.value = Some(value);
    // Граница — для выхода до затрат; затраты те же, что в котировке.
    deal.sale_for.limit = match (floor, std::mem::take(&mut deal.sale_for.limit)) {
        // Предел кнопки меняет только отказ ордера за R (refused): ордер за валюту сети его не стирает.
        (_, had) if button && had.button() => had,
        _ if button => Limit::Any(None),
        (None, _) => Limit::Profit,
        (Some(f), _) => Limit::Least(f.floor - (gross - value)),
    };
    deal.sale_for.net = in_net(q);
    deal.sale_for.stays = q.raw.as_ref().and_then(|r| r.why.clone()).filter(|w| !deal.sale_for.net && w.contains(STAYS));
}

/// Кто продаёт дальше: кнопка человека или автоматика. Сменился — отказы и порог прежнего кнопке не указ: человек соглашался на цену за R, с неё и начинают; а предел кнопки — не порог
/// автоматики. Повтор того же продавца память не трогает; новое нажатие стирает её само (manual.rs, manual_halted.rs, manual_price_exec.rs). Ошибок нет.
pub(super) fn who(deal: &mut Deal, button: bool) {
    if deal.cash.as_ref().is_none_or(|c| c.dex_out.is_none()) {
        return;
    }
    // Монету перегнали: показанная цена была о прежней площадке, её отказы — тоже.
    if matches!(&deal.sale_for.limit, Limit::Shown { at, .. } if *at != deal.at) {
        (deal.sale_for.limit, deal.sale_for.refused) = (Limit::Any(None), Vec::new());
    }
    if deal.sale_for.button == button {
        return;
    }
    if button {
        deal.sale_for = SaleFor::default();
        deal.sale_for.limit = Limit::Any(None);
    } else if deal.sale_for.limit.button() {
        deal.sale_for.limit = Limit::Profit;
    }
    deal.sale_for.button = button;
}

/// Строка хронологии: ордер за валюту сети вместо R, и почему. None — продавали по плану. Ошибок нет.
pub(super) fn note(deal: &Deal, q: &Quote) -> Option<String> {
    let r = planned(deal).filter(|_| deal.sale_for.net)?;
    let why = q.raw.as_ref().and_then(|r| r.why.as_ref()).map(|w| format!(": {w}")).unwrap_or_default();
    Some(format!("Продажа за {}, а не за {}, как в плане{why}", deal.cash.as_ref()?.unit, name(&r)))
}

/// То же человеку, в итог его кнопки: она продаёт без порога, а в вопросе была цена за R; или за R продали, а домой выручка не уедет. Пусто — продали по плану. Ошибок нет.
pub(super) fn told(deal: &Deal, r: &TradeResult) -> String {
    if let (Cash::Token(_), Some(stays)) = (&r.request.cash, &deal.sale_for.stays) {
        return format!("; {stays}");
    }
    let plan = planned(deal).filter(|_| !matches!(r.request.cash, Cash::Token(_)));
    let (Some(plan), Some(cash)) = (plan, &deal.cash) else { return String::new() };
    format!("; продано за {}, а не за {}, как в плане: цена {} {}", cash.unit, name(&plan), crate::notify::human::qty(r.avg_price), cash.unit)
}

/// К отказу в своей паре — что биржа ответила раньше в другой (refused): человек видит обе причины. Отказов не было — ничего. Ошибок нет.
pub(super) fn earlier(deal: &Deal, e: &mut OpError) {
    for (_, cash, why) in deal.sale_for.denied.iter().filter(|x| x.0 == deal.at) {
        let cur = deal.cash.as_ref().and_then(|c| c.name(&deal.at, cash).ok()).unwrap_or_default();
        e.message.push_str(&format!("; до этого биржа отклонила ордер за {cur}: {why}"));
    }
}

/// К отказу ордера за R — почему бот не продал за валюту сети: её цена ниже той, на которую соглашался человек. Ошибок нет.
pub(super) fn explained(deal: &Deal, q: &Quote, e: &mut OpError) {
    let why = q.raw.as_ref().and_then(|r| r.why.as_ref()).filter(|_| planned(deal).is_some() && !deal.sale_for.net);
    if let Some(why) = why {
        e.message.push_str(&format!("; {why}"));
    }
}

/// Биржа отклонила сам ордер: такой же она отклонит снова. Сбой, лимит запросов, ключ, нехватка монет и неизвестный исход о паре не говорят. Ошибок нет.
fn turned_down(e: &OpError) -> bool {
    !e.sent && matches!(e.code, Some(ErrorCode::OrderRejected | ErrorCode::PriceOutOfRange | ErrorCode::InsufficientPermissions | ErrorCode::NotApplicable))
}

/// Ордер в другой паре кончился ничем: её память стёрта — следующий ордер выберет пару заново. Исполнен — её сотрёт sold; исход неизвестен — остаётся: ордер ищут по ней. Возвращает: эту пару. Ошибок
/// нет. Здесь же — граница, по которой отказали продаже по показанной цене: её доля выхода модели, своей валюте.
pub fn ended<T>(deal: &mut Deal, r: &Result<T, OpError>) -> Option<(VenueId, Cash)> {
    let Err(e) = r else { return None };
    if let (Some(plan), Some(bound)) = (planned(deal), Bound::parse(&e.message)) {
        let share = bound.share().filter(|x| *x > Decimal::ZERO && *x < Decimal::ONE);
        if bound.unit == name(&plan) {
            deal.sale_for.real.plan = share;
        } else if bound.unit == unit(deal) {
            deal.sale_for.real.net = share;
        }
    }
    if deal.sale_for.pair.is_none() || e.outcome_unknown() { None } else { deal.sale_for.pair.take() }
}

/// Ордер в другой паре `pair` не прошёл. Возвращает: отклонила биржа — в этой сделке пары больше нет, продавать снова, уже без неё. Ошибок нет.
pub(super) fn deny(deal: &mut Deal, (at, cash): (VenueId, Cash), e: &OpError) -> bool {
    let no = turned_down(e);
    if no {
        deal.sale_for.denied.push((at, cash, e.message.clone()));
    }
    no
}

/// Ордер отклонён до отправки: память отказа его валюты. Сбой, лимит, остановленная очередь и неизвестный исход о валюте не говорят. Принимает: сделку, котировку ордера, ошибку, худшую цену
/// ордера. Метку границы человеку не показывают: дальше текст отказа — без неё (долю уже взяла ended). Ошибок нет.
pub(super) fn refused(deal: &mut Deal, q: &Quote, e: &mut OpError, worst: Option<Decimal>) {
    e.message = plain(&e.message);
    if planned(deal).is_none() {
        return;
    }
    let net = std::mem::take(&mut deal.sale_for.net);
    if e.sent || !matches!(e.code, Some(ErrorCode::QuoteMismatch | ErrorCode::NoRoute | ErrorCode::SwapReverted)) {
        return;
    }
    let price = e.code == Some(ErrorCode::QuoteMismatch);
    // Сколько ордер за R выручил бы по худшей своей цене: меньше на разницу цен, затраты те же.
    let qty = super::relay_part::qty(deal);
    let gross = qty * q.avg_price;
    let part = worst.and_then(|w| w.checked_div(q.own_price().get()));
    if let (Limit::Any(_), false, Some(part), Some(value)) = (&deal.sale_for.limit, net, part, deal.sale_for.value) {
        deal.sale_for.limit = Limit::Any(Some(Floor { gross: gross * part, costs: gross - value, qty }));
    }
    let part = super::relay_part::capped(deal).then_some(qty);
    let all = &mut deal.sale_for.refused;
    all.retain(|x| x.net != net);
    // Другую валюту отклонили по цене: без новой цены вернуться к ней нельзя — повтор ждёт и теперь.
    if deal.refused_worst.is_none() && all.iter().any(|x| x.price) {
        deal.refused_worst = Some(worst.unwrap_or_default());
    }
    all.push(Refused { net, worst, price, part });
}

/// Ордер исполнен: отказ этой валюты забыт; продали за R — снова обычный порядок. Остаток судят за ту валюту, за которую продали. Ошибок нет.
pub(super) fn sold(deal: &mut Deal, cash: &Cash) {
    // Остаток выбирает пару заново.
    forget(deal);
    if planned(deal).is_none() {
        return;
    }
    let net = !matches!(cash, Cash::Token(_));
    // Порог проданного о цене остатка не говорит. У кнопки предел — по цене монеты: показанная человеку цена остаётся остатку той же долей, за что бы часть ни продали; предел от отказа R — только после валюты сети: за R
    // новый даст первый же её отказ.
    let limit = match std::mem::take(&mut deal.sale_for.limit) {
        had @ Limit::Shown { .. } => had,
        had if net && had.button() => had,
        _ if deal.sale_for.button => Limit::Any(None),
        _ => Limit::Profit,
    };
    (deal.sale_for.net, deal.sale_for.value, deal.sale_for.limit) = (net, None, limit);
    deal.sale_for.refused.retain(|x| net && !x.net);
}

#[cfg(test)]
#[path = "sell_for_tests.rs"]
mod tests;
