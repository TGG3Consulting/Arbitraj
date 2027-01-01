//! Файл: core/sell_for.rs
//! Что делает: решение 770, П7.2, часть 3 — за что DEX продаёт монету сделки, чей план — продажа за валюту возврата R (Deal.cash.dex_out), а не за валюту сети D:
//! - обычно — только за R: вопрос к DEX один, D не спрашивают;
//! - пути, глубины или курса за R нет — за D. Общий сбой (узел, срок, лимит) — ошибка, как раньше: D упала бы так же;
//! - ордер отклонён до отправки — котируются обе, рядом; берётся та, что выгоднее вместе с возвратом домой (cash_return_way.rs price — одна для обеих, только память). Не посчитать хоть
//!   одну — сравнивается выручка, и строка хронологии это говорит. Поровну — R;
//! - у каждой валюты своя память отказа: маршрут, который не исполнился (проба откатилась, пути нет), при той же цене уступает другой валюте; после отказа по цене повтор ждёт другой
//!   цены выбранной валюты (sell_fresh.rs). Без новой цены ордера за R и за D не чередуются (урок ETH 04.12);
//! - исход неизвестен — второй продажи нет: отказом это не считается.
//!
//! План сделки не меняется: выручка за D едет своим маршрутом (cash_return_way.rs choose), за R — по плану. Память — только в процессе: после перезапуска снова R.
//! Кто вызывает: trade_ops.rs (deal_quote), sell.rs, sell_fresh.rs, deal_cash/fact.rs (sold_at). От чего зависит: trade_ops.rs (quote_in), cash_return_way.rs, manual_price.rs (sold_cash), worst.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;

use crate::core::types::{Cash, Quote, Side};
use crate::gateway::errors::ErrorCode;

use super::deal::Deal;
use super::engine::{Core, lk};
use super::op_error::OpError;

/// За что сделка продаёт сейчас и что уже отказано.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SaleFor {
    /// Ордер — за валюту сети вместо R плана.
    pub net: bool,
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

impl SaleFor {
    /// Отказ этой валюты при этой же цене.
    fn hit(&self, net: bool, worst: Decimal) -> Option<&Refused> {
        self.refused.iter().find(|x| x.net == net && x.worst == Some(worst))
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

/// Почему выбрана валюта сети, по сделкам: пишет котировка, в хронологию переносит продажа.
static WHY: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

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
    let say = |why: String| drop(lk(&WHY).insert(deal.id.clone(), why));
    if deal.sale_for.refused.is_empty() {
        let no = match Box::pin(super::trade_ops::quote_in(core, deal, r)).await {
            Ok(got) => return Ok(got),
            Err(no) if !no.no_way => return Err(no.e),
            Err(no) => no.e,
        };
        let got = match Box::pin(super::trade_ops::quote_in(core, deal, &Cash::Base)).await {
            Ok(got) => got,
            Err(e) => return Err(neither(no, e.e)),
        };
        say(format!("за {} не продать: {no}", name(r)));
        return Ok(got);
    }
    // Рядом, а не по очереди: срок один на обе.
    let both = futures_util::future::join(
        Box::pin(super::trade_ops::quote_in(core, deal, r)),
        Box::pin(super::trade_ops::quote_in(core, deal, &Cash::Base)),
    );
    match both.await {
        (Ok(a), Ok(b)) => {
            let (first, why) = Box::pin(better(core, deal, (&a, &b))).await;
            if first {
                return Ok(a);
            }
            say(why);
            Ok(b)
        }
        (Ok(a), Err(_)) => Ok(a),
        (Err(no), Ok(b)) => {
            say(format!("за {} не продать: {}", name(r), no.e));
            Ok(b)
        }
        (Err(no), Err(e)) => Err(neither(no.e, e.e)),
    }
}

/// Продавать ли за R (`a`), и почему, если нет. Ошибок нет.
async fn better(core: &Core, deal: &Deal, (a, b): (&Got, &Got)) -> (bool, String) {
    let (no_a, no_b) = (broken(core, deal, &a.1).await, broken(core, deal, &b.1).await);
    if no_a != no_b {
        return (no_b, "прошлый ордер за валюту возврата по этой цене не исполнился".into());
    }
    let (x, y) = (Box::pin(home(core, deal, a)).await, Box::pin(home(core, deal, b)).await);
    let show = |v: Decimal| v.round_dp(4).normalize();
    match x.zip(y) {
        Some((x, y)) => (x >= y, format!("с возвратом выйдет {} против {}", show(y), show(x))),
        None => (a.0 >= b.0, format!("выручка {} против {}; затраты возврата сейчас не посчитать, сравнивалась она", show(b.0), show(a.0))),
    }
}

/// Маршрут этой валюты по этой цене уже не исполнился. Ошибок нет.
async fn broken(core: &Core, deal: &Deal, q: &Quote) -> bool {
    let Some(w) = worst(core, deal, q).await else { return false };
    deal.sale_for.hit(in_net(q), w).is_some_and(|x| !x.price)
}

/// Сколько останется после возврата домой. None — не посчитать из памяти. Ошибок нет.
async fn home(core: &Core, deal: &Deal, got: &Got) -> Option<Decimal> {
    let routed = deal.cash.as_ref()?.goes == Some(super::deal_cash::Goes::Route);
    // Домой — на кошелёк DEX: обмен пришедшего идёт через его пулы, а газ — третья монета.
    if !routed || super::daily_venue::is_dex(core, &deal.direction.buy_on.0) {
        return None;
    }
    let (cur, sum) = super::manual_price::sold_cash(core, deal, &got.1, super::relay_part::qty(deal)).ok()?;
    let cur = cur?;
    let cost = super::cash_return_way::price(core, deal, &deal.at, (Some(cur.as_str()), sum), None).await?;
    cost.ok().map(|cost| got.0 - cost)
}

/// Худшая цена ордера DEX по котировке — в валюте, за которую продаём. None — не посчитать. Ошибок нет.
pub(super) async fn worst(core: &Core, deal: &Deal, q: &Quote) -> Option<Decimal> {
    let w = super::worst::worst_order(core, &deal.at, deal.held_asset(), &paid(q), Side::Sell, deal.qty, q.own_price().get()).await.ok()?;
    Some(w.price.get())
}

/// Отклонён ли уже ордер за эту валюту по этой цене. None — памяти по валютам у сделки нет. Ошибок нет.
pub(super) fn same(deal: &Deal, q: &Quote, worst: Decimal) -> Option<bool> {
    (!deal.sale_for.refused.is_empty()).then(|| deal.sale_for.hit(in_net(q), worst).is_some())
}

/// Решили продавать по этой котировке: ордер, его пара и отметка — за ту же валюту. Ошибок нет.
pub(super) fn take(deal: &mut Deal, q: &Quote) {
    deal.sale_for.net = planned(deal).is_some() && in_net(q);
}

/// Строка хронологии: ордер за валюту сети вместо R, и почему. None — продавали по плану. Ошибок нет.
pub(super) fn note(deal: &Deal) -> Option<String> {
    let r = planned(deal).filter(|_| deal.sale_for.net)?;
    let why = lk(&WHY).remove(&deal.id).map(|w| format!(": {w}")).unwrap_or_default();
    Some(format!("Продажа за {}, а не за {}, как в плане{why}", deal.cash.as_ref()?.unit, name(&r)))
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

/// Ордер исполнен: отказ этой валюты забыт; продали за R — снова обычный порядок. Ошибок нет.
pub(super) fn sold(deal: &mut Deal, cash: &Cash) {
    if planned(deal).is_none() {
        return;
    }
    lk(&WHY).remove(&deal.id);
    let net = !matches!(cash, Cash::Token(_));
    deal.sale_for.refused.retain(|x| net && !x.net);
}
