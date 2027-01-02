//! Файл: core/trade_ops.rs
//! Что делает: одна покупка или продажа через шлюз (шаг 5 ТЗ) и оценка «сколько получим, если продать
//! сейчас». Худшая цена: у ПРОДАЖИ на бирже — самый глубокий уровень текущего стакана, нужный на весь объём
//! (лимитный ордер по уровням); у ПОКУПКИ на бирже — худший уровень стакана ПЛАНА (решение 262: Calc::buy_worst от
//! вызывающего, не текущий стакан); у DEX — котировка с допуском exec.dex_slippage_pct, у покупки — или граница (591).
//! Ошибка — по правилу шлюза (rules_apply.rs): повтор, только если так задано правилом; «не исполнился» —
//! тоже ошибка (стартовое правило: отменить, не повторять). Газ обмена — в статистику монеты. Решение 236, дополнение:
//! газ вне итога обмена (approve, чаевые, газ неудачных попыток) — вызывающему для затрат сделки (deal_gas.rs).
//! Кто вызывает: executor.rs, stuck.rs, manual.rs, sell_range_run.rs; deal_value / sell_value — sell.rs, sell_unsent.rs, relay*.rs,
//! partial.rs, daily_value.rs (решение 220: котировка кошельком сделки).
//! Худшая цена — worst.rs (та же у расчёта, решение 66); у ордера, кроме покупки на бирже, — только по свежему стакану
//! (решение 227); у покупки на бирже — из плана (решение 262).
//! Решение 238: котировка исполнения биржи (sell_value) и худшая цена ордера — один стакан (exec_book.rs).
//! Решение 238 (ревью, п. 3): котировка продажи отдаёт и стакан, по которому посчитана (sell_quote / deal_quote →
//! exec_book::Book), — первая попытка ордера (trade_seen) считает худшую цену по нему же (worst::worst_of), а не по
//! новому снимку; повторы — по свежему стакану (ревью п. 1).
//! От чего зависит: engine.rs, worst.rs, rules_apply.rs, gas_stats.rs, convert.rs, risk.rs, outcome_resolve.rs.
//! Покупка с бюджетом (решение 66): qty × худшая цена (лимит биржи из плана, допуск DEX) больше бюджета — ордер не
//! ставится.
//! Решение 177: у продажи — признак выхода из позиции (TradeRequest.exit_position, продажа DEX по квотеру).
//! t78 (дополнение 10.11 к 247/252): признак продажи выхода (gateway/exit_scope.rs) несёт id сделки — у продажи сделки и
//! её котировки (deal_quote); адаптер DEX берёт по нему налоги, перепроверенные кошельком сделки.
//! Решение 231: «исход неизвестен» с «чем найти» — после паузы площадки бот ищет ордер сам (outcome_resolve.rs); найден
//! окончательный итог — разбирается как обычный ответ на ордер; не найден за срок — как раньше, ручная проверка.
//! Решение 268: продажа РЫНОЧНЫМ ордером биржи (trade_seen с признаком market → контракт trade_market_sell) — только из
//! sell_range_run.rs после отказа лимитного ордера «цена вне диапазона биржи»; строго один раз (правило «Повторить» не
//! действует).
//! Решение 751 (владелец 28.12): обычного стакана биржи на всё не хватило — котировка, порог и первая попытка ордера идут по самому
//! полному стакану (deep_book.rs); лимит такого ордера не ниже цены порога на каждой попытке, без порога автомат не продаёт;
//! повтор — по обычному стакану, а не хватило его — возвращается отказ первой попытки. Рыночный ордер 268 — без изменений.
//! Настройки: exec.dex_slippage_pct (по площадке DEX), venue.quote_asset; risk.outcome_poll_s, risk.outcome_max_s
//! (через outcome_resolve.rs).

use std::sync::Arc;
use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::types::{
    Asset, Cash, CostKind, DexAccountId, DexRoute, Direction, Quote, Side, TradeRequest, TradeResult, TradeStatus,
    VenueId,
};
use crate::gateway::contract::{Venue, VenueKind};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::tip_budget::{self, ProfitBudget};
use crate::settings::read::At;

use super::convert;
use super::deal_gas::Wasted;
use super::engine::{Core, lk, rd};
use super::op_error::OpError;
use super::rules_apply::{self, Next};

/// Вид площадки из реестра. Ошибка: площадки нет.
pub fn kind(core: &Core, v: &VenueId) -> Result<VenueKind, String> {
    rd(&core.inner.kinds)
        .iter()
        .find(|(id, _)| id == v)
        .map(|(_, k)| *k)
        .ok_or_else(|| format!("площадки {} нет в реестре", v.0))
}

pub use super::worst::{Worst, worst_price};

/// Покупка или продажа. Принимает: ядро, id сделки, площадку, монету, валюту пары (решение 770: в ней цена, худшая цена и бюджет), сторону, количество,
/// маршрут DEX из котировки, среднюю цену котировки, худший уровень покупки плана (решение 262: Calc::buy_worst —
/// лимит ордера покупки на бирже; покупка DEX — граница 591 или None), бюджет покупки (решение 66: qty × худшая
/// цена не больше его — иначе ордер не ставится; None — без предела), место для газа вне итога обмена (решение 236,
/// дополнение: Some — сделка, вызывающий вносит его в затраты сделки deal_gas::charge; None — без сделки, газ впустую — только в
/// статистику монеты, как раньше). Возвращает: факт (исполнено полностью или частично).
/// Ошибки: текст причины (не исполнился, отклонён, нет данных, бюджет) — уже в журнале и уведомлениях.
#[allow(clippy::too_many_arguments)]
pub async fn trade(
    core: &Core,
    deal: &str,
    v: &VenueId,
    a: &Asset,
    cash: &Cash,
    side: Side,
    qty: Decimal,
    route: Option<DexRoute>,
    avg: Decimal,
    plan_worst: Option<crate::core::types::OwnPx>,
    cap: Option<Decimal>,
    gas: Option<&mut Vec<Wasted>>,
) -> Result<TradeResult, OpError> {
    let mut seen = None;
    trade_as(
        core, deal, v, a, cash, side, qty, route, avg, plan_worst, cap, None, &mut seen, gas, None, false,
    )
    .await
}

/// Покупка сделки по её плану: пара, цены и предел — из плана, в валюте пары (решение 770). Принимает: ядро, id сделки, направление, план, худшую цену
/// (биржа — худший уровень плана, решение 262; DEX — граница 591 или None), предел списания в валюте сети и свободно на счёте в валюте пары (None — не
/// прочитано), место для газа вне итога обмена. Предел «количество × худшая цена» — за вычетом доли комиссии в котируемой монете (решение 219).
/// Возвращает и ошибки: как trade; у плана нет курса второй валюты — ордера нет.
pub async fn buy(
    core: &Core,
    deal: &str,
    d: &Direction,
    plan: &super::costs::Calc,
    worst: Option<crate::core::types::OwnPx>,
    (cap, own): (Decimal, Option<Decimal>),
    gas: &mut Vec<Wasted>,
) -> Result<TradeResult, OpError> {
    let q = &plan.buy_quote;
    let cap = plan.own_order_cap(cap, own).map_err(|e| OpError::from(format!("предел покупки не посчитать: {e} — ордер не ставится")))?;
    let (route, avg) = (q.route.clone(), q.own_price().get());
    trade(core, deal, &d.buy_on, &d.asset, &d.buy_cash, Side::Buy, plan.qty, route, avg, worst, Some(cap), Some(gas)).await
}

/// trade_as продажи сделки (sell.rs, sell_range_run.rs); `cash` — за что продаём: та же пара, что у котировки (deal_cash.rs sold_at). Принимает и
/// возвращает: как trade_as.
#[allow(clippy::too_many_arguments)]
pub async fn trade_seen(
    core: &Core,
    deal: &str,
    v: &VenueId,
    a: &Asset,
    side: Side,
    qty: Decimal,
    cash: &Cash,
    route: Option<DexRoute>,
    avg: Decimal,
    plan_worst: Option<crate::core::types::OwnPx>,
    cap: Option<Decimal>,
    book: Option<super::exec_book::Book>,
    seen: &mut Option<Worst>,
    gas: Option<&mut Vec<Wasted>>,
    remeasure: Option<crate::core::types::Remeasure>,
    market: bool,
) -> Result<TradeResult, OpError> {
    trade_as(core, deal, v, a, cash, side, qty, route, avg, plan_worst, cap, book, seen, gas, remeasure, market).await
}

/// Решение 770: бюджет чаевых ордера. Продажа на DEX за валюту возврата — с её курсом входа в сделку: выход обмена в ней, бюджет — в валюте сети. None —
/// бюджета или курса нет: чаевых от прибыли не будет. Ошибок нет.
fn tips(core: &Core, deal: &str, v: &VenueId, cash: &Cash) -> Option<ProfitBudget> {
    let budget = tip_budget::current()?;
    let Cash::Token(x) = cash else { return Some(budget) };
    let one = lk(&core.inner.deals).get(deal)?.cash.as_ref()?.to_unit(v, &x.0, Decimal::ONE).ok()?;
    (one > Decimal::ZERO).then(|| budget.sold_at(one))
}

/// Как trade, плюс по чему посчитана худшая цена последней попытки (решение 227: продажа пишет её в хронологию
/// сделки — sell.rs). Принимает: как trade, стакан котировки (решение 238, ревью п. 3: Some — у биржи худшая цена
/// ПЕРВОЙ попытки считается по этому стакану — котировка и ордер по одному снимку; повторы — по свежему; None — стакан
/// берётся заново) и место для Worst (None — до расчёта худшей цены не дошло).
/// Решение 236, дополнение (техлид 09.11): в `gas` (если Some) — газ, которого нет в итоге исполненного обмена
/// (TradeResult.fees): approve и чаевые канала успеха; весь газ каждой неудачной попытки (откат, отмена, занявшая
/// nonce, обмен без монет, approve до ошибки). Исход неизвестен — газ транзакции берётся, только если исход так и не
/// найден (найденный итог несёт свой газ — иначе вошёл бы дважды); approve до ошибки — всегда.
/// Решение 247: `remeasure` — граница пере-замера продажи DEX (TradeRequest.remeasure, core/remeasure.rs);
/// None — без пере-замера; у покупки не ставится.
/// Решение 262: `plan_worst` — как у trade: у покупки на бирже лимит каждой попытки — он (стакан не берётся); не задан
/// у покупки на бирже — ордер не ставится. Решение 661: у лимитной продажи `plan_worst` — нижняя цена (sell.rs).
/// Решение 268: `market` — продажа РЫНОЧНЫМ ордером биржи (контракт trade_market_sell) вместо лимитного; ставит только
/// core/sell_range_run.rs после отказа «цена вне диапазона биржи». Всё остальное — тот же путь (худшая цена считается для
/// запроса и хронологии, в рыночный ордер не идёт); рыночная продажа отправляется строго один раз — правило шлюза
/// «Повторить» её не повторяет. У покупки не ставится. У рыночной продажи без стакана (`book` = None) `plan_worst` —
/// заданная цена оценки (худшая цена отклонённого лимитного ордера), стакан заново не берётся.
/// Ошибки: как trade; «стакан устарел» (worst.rs worst_order); покупка на бирже без худшего уровня плана.
#[allow(clippy::too_many_arguments)]
pub async fn trade_as(
    core: &Core,
    deal: &str,
    v: &VenueId,
    a: &Asset,
    cash: &Cash,
    side: Side,
    qty: Decimal,
    route: Option<DexRoute>,
    avg: Decimal,
    plan_worst: Option<crate::core::types::OwnPx>,
    cap: Option<Decimal>,
    mut book: Option<super::exec_book::Book>,
    seen: &mut Option<Worst>,
    mut gas: Option<&mut Vec<Wasted>>,
    remeasure: Option<crate::core::types::Remeasure>,
    market: bool,
) -> Result<TradeResult, OpError> {
    // Решение 268: рыночным ордером — только продажа.
    let market = market && side == Side::Sell;
    let in_deal = gas.is_some();
    let mut add = |w: Vec<Wasted>| {
        if let Some(g) = gas.as_mut() {
            g.extend(w);
        }
    };
    let op = if side == Side::Buy {
        "Покупка"
    } else {
        "Продажа"
    };
    let mut attempt = 0;
    // Решение 751: ордер по самому полному стакану — не дешевле цены порога на любой попытке; порога нет — решает человек.
    let floor = super::deep_book_rule::guard(book.as_ref(), plan_worst, remeasure.as_ref(), market)?;
    let plan_worst = plan_worst.or(floor);
    let deep = book.as_ref().is_some_and(|b| b.snap.asked().is_some());
    let mut refused: Option<OpError> = None;
    // Решение 231: итог операции с неизвестным исходом, найденный ботом (outcome_resolve.rs), — разбирается ниже как
    // ответ на ордер (тот же путь: имена монет, газ, «не исполнилась» по правилам шлюза), без новой постановки.
    let mut found: Option<TradeResult> = None;
    loop {
        let (x, req, res) = match found.take() {
            Some(r) => (None, r.request.clone(), Ok(r)),
            None => {
                attempt += 1;
                // Решение 238: у ордера биржи — тот же стакан и та же мера свежести, что у котировки исполнения
                // (exec_book.rs: стакан адаптера или снимок REST, если поток устарел); REST не ответил после повтора —
                // ошибка без кода безопасного повтора (алерт, а не повторы по тому же стакану).
                // Решение 238 (ревью, п. 3): первая попытка — по стакану котировки (тот же снимок, по которому
                // проверен порог); дальше — book пуст, стакан берётся заново (после ордера снимок забыт, п. 1).
                // Решение 262 (ТЗ «Покупка на A»: «с ценой не выше худшего уровня из плана»): покупка на бирже — лимит
                // из плана на каждой попытке, текущий стакан для него не берётся (было с 3a1e429: стакан в момент
                // ордера — живой случай BTW: план 0.9552, ордер 1.48). Решение 591: граница покупки DEX — так же.
                let cex_buy = side == Side::Buy && kind(core, v)? == VenueKind::Cex;
                let w = match (cex_buy, plan_worst, book.take()) {
                    (_, Some(p), _) if side == Side::Buy => super::worst::of_plan(p),
                    (true, _, _) => {
                        return Err(OpError::from(format!(
                            "{op} {qty} {} на {}: нет худшего уровня плана — лимит покупки только из плана \
                             (решение 262), ордер не ставится",
                            a.ticker, v.0
                        )));
                    }
                    // Решение 268 (кнопка без свежей котировки): рыночная продажа с заданной ценой оценки — худшая цена
                    // только что отклонённого лимитного ордера; в рыночный ордер цена не идёт (у адаптера — оценка суммы).
                    (false, Some(p), None) if market => super::worst::of_plan(p),
                    (false, _, Some(b)) => super::worst::worst_of(v, &b, side, qty)?,
                    (false, _, None) => {
                        // Решение 770: повтор в другой паре монеты — только по кадру из памяти; нет его — сбой на час, продажа выберет пару заново.
                        let w = match super::sell_pair::again(core, deal, v, cash, side, super::cash_route::LOCKED) {
                            Some(book) => book.and_then(|b| super::worst::worst_of(v, &b, side, qty)),
                            None => super::worst::worst_order(core, v, a, cash, side, qty, avg).await,
                        };
                        // Решение 751: повтору обычного стакана не хватает — итог первой попытки, а не «глубины нет».
                        w.map_err(|e| refused.take().unwrap_or(e))?
                    }
                };
                // Решение 661: у лимитной продажи `plan_worst` — нижняя цена части (sell_split.rs): на любой попытке, и по
                // свежему стакану после повтора, лимит не дешевле её. Прочие продажи цену плана не передают.
                let w = match plan_worst {
                    Some(p) if side == Side::Sell && !market => Worst {
                        price: w.price.max(p),
                        ..w
                    },
                    _ => w,
                };
                *seen = Some(w);
                let worst = w.price;
                // Решение 66: списание по худшей цене (у покупки на бирже — из плана, решение 262) не выходит за бюджет.
                if let Some(cap) = cap
                    && side == Side::Buy
                    && qty * worst.get() > cap
                {
                    return Err(OpError::from(format!(
                        "{op} {qty} {}: списание по худшей цене {worst} — {} больше бюджета {cap}, ордер не ставится",
                        a.ticker,
                        qty * worst.get()
                    )));
                }
                let req = TradeRequest {
                    venue: v.clone(),
                    // Решение 211: ордер площадки — с её тикером монеты; результат — обратно в монету ядра (ниже).
                    asset: super::venue_ticker::on_venue(core, a, v),
                    side,
                    qty,
                    worst_price: worst,
                    deal_id: deal.to_string(),
                    route: route.clone(),
                    // Решение 177: каждая продажа отсюда — выход из позиции: монета уже куплена (продажа сделки —
                    // sell.rs, в том числе продажа на DEX в сделке CEX → DEX; застрявшая монета; кнопки человека;
                    // «Продать» в «Балансах»). Покупка — нет. Циклы DEX ↔ DEX сюда не ходят (cycle_deal.rs, свой
                    // запрос) — у них сверка с квотером — стоп.
                    exit_position: side == Side::Sell,
                    // Решение 247: пере-замер — только у продажи (граница — от вызывающего, core/remeasure.rs).
                    remeasure: remeasure.clone().filter(|_| side == Side::Sell),
                    cash: cash.clone(),
                    client_id: None,
                };
                // Решение 132: DEX — кошелёк сделки.
                match super::dex_account::venue_deal(core, deal, v).await {
                    Ok(x) => {
                        // Решение 247, п. В: продажа — выход из позиции (как exit_position), пороги входа не нужны.
                        let res = if side == Side::Sell {
                            // Решение 268: рыночная продажа биржи (ядро — sell_range_run.rs) — другой метод контракта,
                            // тот же путь (одна точка ожидания: состояние задачи не растёт).
                            let job = if market {
                                x.trade_market_sell(req.clone())
                            } else {
                                x.trade(req.clone())
                            };
                            // Решение 770: продажа за валюту возврата — бюджет чаевых с её курсом.
                            let job = match cash {
                                Cash::Token(_) => Box::pin(tip_budget::scope(tips(core, deal, v, cash), job)),
                                _ => job,
                            };
                            crate::gateway::exit_scope::scope(Some(deal), job).await
                        } else {
                            super::cash_order::order(
                                core,
                                x.clone(),
                                req.clone(),
                                u64::from(attempt),
                                false,
                            )
                            .await
                        };
                        // Решение 238 (ревью, п. 1): ордер биржи ушёл — снимок REST стакана пары и стороны больше не
                        // факт (IOC не исполнился или съел уровни снимка): следующая попытка — по свежему стакану.
                        if kind(core, v) == Ok(VenueKind::Cex) {
                            super::exec_book::forget(core, v, a, cash, side);
                            super::deep_book::forget(core, v, a, cash);
                        }
                        (Some(x), req, res)
                    }
                    Err(e) => {
                        let e = GatewayError::new(ErrorCode::NotConfigured, Some(v.clone()), e);
                        (None, req, Err(e))
                    }
                }
            }
        };
        let res = res.map(|mut r| {
            // Решение 219: каждая монета комиссии — в имя ядра.
            for f in &mut r.fees {
                f.asset = super::venue_ticker::name_back(core, a, v, &f.asset);
            }
            r.request.asset = a.clone();
            r
        });
        let err = match res {
            Ok(r) => {
                if let Some(tx) = &r.chain {
                    super::gas_stats::record_tx_as(core, a, tx, in_deal).await;
                }
                if r.status != TradeStatus::NotFilled && r.filled_qty > Decimal::ZERO {
                    super::risk::on_ok(core, v);
                    add(super::deal_gas::of_filled(&r));
                    return Ok(r);
                }
                // Решение 236, дополнение: итог «не исполнилась» отбрасывается — его газ (fees) в сделку не попадёт иначе.
                if let Some(tx) = &r.chain {
                    add(super::deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas));
                }
                GatewayError::new(
                    ErrorCode::OrderNotFilled,
                    Some(v.clone()),
                    format!("{op} {qty} {} не исполнилась", a.ticker),
                )
            }
            Err(e) => {
                if let Some(tx) = &e.tx {
                    super::gas_stats::record_tx_as(core, a, tx, in_deal).await;
                    // Исход неизвестен — газ транзакции ниже, если исход так и не найден.
                    if e.code != ErrorCode::OutcomeUnknown {
                        add(super::deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas));
                    }
                }
                add(super::deal_gas::of_err_approve(&e));
                e
            }
        };
        // Решение 268 (ревью 2): ошибка рыночного ордера код PriceOutOfRange не несёт никогда — и у найденного исхода.
        let err = market_code(market, err);
        // Решение 496: кошелёк сделки и «продажа выхода» — для паузы кошелька (не площадки) и счёта ошибок подряд.
        let acc = super::dex_account::of_deal(core, deal).ok().flatten();
        let who = rules_apply::Who {
            acc: acc.as_ref(),
            exit: side == Side::Sell,
            polled: true,
        };
        match rules_apply::on_error_as(core, op, v, who, Some(deal), &err, attempt).await {
            // Решение 268: рыночная продажа — строго один раз, правило «Повторить» на неё не действует (ниже — как Stop).
            Next::Retry { pause_ms } if !market => {
                // Повтор после «исход неизвестен» (если так задано правилом): газ уже в факте — потрачен.
                if err.code == ErrorCode::OutcomeUnknown
                    && let Some(tx) = &err.tx
                {
                    add(super::deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas));
                }
                refused = deep.then(|| OpError::from(&err));
                tokio::time::sleep(Duration::from_millis(pause_ms)).await
            }
            Next::Retry { .. } | Next::Stop => {
                // Решение 231: исход неизвестен — бот ищет ордер по «чем найти» из ошибки; нашёл — разбор как ответа.
                // Отклонён площадкой — окончательно, ничего не исполнено: как обычный отказ ордера, без повтора.
                if let Some(x) = x.as_ref().filter(|_| err.code == ErrorCode::OutcomeUnknown)
                    && let Some(r) =
                        super::outcome_resolve::trade(core, op, deal, v, x, &req, &err).await
                {
                    match r {
                        Ok(r) => {
                            found = Some(r);
                            continue;
                        }
                        Err(rejected) => {
                            let rejected = market_code(market, rejected);
                            // Газ найденного факта (откат, отмена, занявшая nonce) — в статистику, как обычный путь.
                            if let Some(tx) = &rejected.tx {
                                super::gas_stats::record_tx_as(core, a, tx, in_deal).await;
                                add(super::deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas));
                            }
                            return Err(OpError::from(&rejected));
                        }
                    }
                }
                // Исход так и не найден: газ, что уже есть в факте транзакции (квитанция), — потрачен.
                if err.code == ErrorCode::OutcomeUnknown
                    && let Some(tx) = &err.tx
                {
                    add(super::deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas));
                }
                return Err(OpError::from(&err));
            }
        }
    }
}

/// Решение 268 (ревью 2): ошибка РЫНОЧНОГО ордера (market) никогда не несёт код PriceOutOfRange — он заменяется на
/// OrderRejected (GatewayError::no_price_range): покрывает и ответ адаптера, и исход, найденный ботом
/// (outcome_resolve.rs → order_state адаптера). Принимает: рыночный ли ордер, ошибку. Возвращает: ошибку. Ошибок нет.
pub fn market_code(market: bool, e: GatewayError) -> GatewayError {
    if market { e.no_price_range() } else { e }
}

/// Решение 220: сколько получим, если продать ВСЕ монеты сделки там, где они лежат (deal.at), — котировка кошельком
/// СДЕЛКИ (dex_account::of). Так маршрут, который этот кошелёк не соберёт (межроутерный без исполнителя), не выбирается.
/// Принимает: ядро, сделку. Возвращает: как sell_value. Ошибки: как sell_value; сделка с DEX без счёта (dex_account::of).
pub async fn deal_value(core: &Core, deal: &super::deal::Deal) -> Result<(Decimal, Quote), String> {
    deal_quote(core, deal)
        .await
        .map(|(v, q, _)| (v, q))
        .map_err(|e| e.message)
}

/// Как deal_value, но ошибка — с кодом (решение 238, ревью п. 2: стакан для ордера без venue.book_stale_ms —
/// NotConfigured; застрявшая монета не ждёт его вечно — stuck.rs). Принимает: как deal_value. Возвращает: как
/// deal_value и стакан котировки биржи (ревью п. 3 — для trade_seen; None — DEX).
/// Ошибки: как deal_value; код — только у ошибок с кодом (стакан для ордера, exec_book.rs), прочие — без кода.
/// Дополнение (Тигран 09.11: согласовано): у сделки с DEX нет счёта и нет кошелька переноса (dex_account::of —
/// привязка не задана) — NotConfigured.
/// Ответ — коробкой, собранной до ожидания: выбор валюты не кладёт своих кадров на стек продажи (сторож — tests/core_exec_range_stack.rs).
pub fn deal_quote<'a>(core: &'a Core, deal: &'a super::deal::Deal) -> super::sell_for::Ask<'a> {
    deal_quote_as(core, deal, super::cash_route::LOCKED)
}

/// То же на бирже — только в своей паре сделки: другие не смотрят, как под замком обменов. Принимает и возвращает: как deal_quote.
pub(super) fn own_quote<'a>(core: &'a Core, deal: &'a super::deal::Deal) -> super::sell_for::Ask<'a> {
    deal_quote_as(core, deal, true)
}

/// То же; `locked` — другие пары биржи не смотреть.
pub(super) fn deal_quote_as<'a>(core: &'a Core, deal: &'a super::deal::Deal, locked: bool) -> super::sell_for::Ask<'a> {
    // Решение 770: план — продажа на DEX за валюту возврата; не выходит за неё — за валюту сети (sell_for.rs). На бирже — своя пара или другая, где останется больше (sell_pair.rs).
    match super::deal_cash::planned(deal) {
        r @ crate::core::types::Cash::Token(_) => super::sell_for::quote(core, deal, r),
        cash => super::sell_pair::quote(core, deal, cash, locked),
    }
}

/// Котировка продажи сделки за `cash`. Ошибки: как у deal_quote; дело в самой валюте — с пометкой (Miss).
pub(super) async fn quote_in(core: &Core, deal: &super::deal::Deal, cash: crate::core::types::Cash) -> Result<super::sell_for::Got, super::sell_for::Miss> {
    let acc = super::dex_account::of(core, deal).map_err(OpError::not_configured)?;
    let (v, a) = (&deal.at, deal.held_asset());
    // t78: продажа ЭТОЙ сделки — адаптер DEX берёт её налоги, перепроверенные кошельком сделки (gateway/exit_scope.rs).
    // Решение 496: котировка продажи сделки — под номером ступени цены газа повторной продажи (план = факт: газ
    // считается по цене, с которой уйдёт транзакция).
    // Решение 528: продажа доступной части здесь — количество под пределом части (relay_part.rs; нет предела — deal.qty).
    // Решение 770: пара — та, за которую сделка продаёт; числа — в валюте сети, по курсам её входа. Снимка валют нет — основная, без курсов.
    let unit = super::cash_rate::unit_of_deal(core, deal);
    let qty = super::relay_part::qty(deal);
    let quote = sell_quote_boxed(core, acc.as_ref(), v, a, &cash, qty, &deal.id, unit.as_ref());
    let quote = super::deep_book_rule::for_deal(deal, quote); // Решение 751: вложено 0 — без самого полного стакана.
    crate::gateway::exit_scope::rung_scope(deal.exit_misses, quote)
        .await
        .map(|(_, (net, q, book))| (net, q.by(unit.as_ref()), book))
}

/// Сколько получим чистыми в валюте сети сделки (решение 530; конвертаций нет), если продать qty сейчас: котировка × количество минус затраты
/// продажи вне цены. Решение 220: котировка DEX — контекстом кошелька `acc`, которым пойдёт продажа (его исполнитель
/// решает, исполним ли межроутерный маршрут; без счёта котировал кошелёк строки «Пробы» — живые HOLO, PORTO, ATA:
/// маршрут выбран под исполнитель «Проб», а продажа кошельком сделки без исполнителя ушла в бандл и отказала).
/// Принимает: ядро, счёт DEX (None — биржа или DEX не участвует), площадку, монету, количество.
/// Возвращает: (сумма, котировка). Ошибки: нет котировки или глубины, нет курса затрат, нет кошелька.
pub async fn sell_value(
    core: &Core,
    acc: Option<&DexAccountId>,
    v: &VenueId,
    a: &Asset,
    qty: Decimal,
) -> Result<(Decimal, Quote), String> {
    sell_quote(core, acc, v, a, qty)
        .await
        .map(|(v, q, _)| (v, q))
        .map_err(|e| e.message)
}

/// Как sell_value, но ошибка — с кодом (решение 238, ревью п. 2): ошибка стакана для ордера (exec_book.rs) — со своим
/// кодом (NotConfigured — не задана venue.book_stale_ms), прочие — без кода, тем же текстом.
/// Дополнение (Тигран 09.11: согласовано): «не задана настройка или привязка» на этом пути — тоже NotConfigured (тот же
/// текст): кошелька счёта нет (шлюз get_as → for_account), котировка DEX отказала с NotConfigured, не задана
/// venue.quote_asset. Прочие коды (площадка не подключена, сеть, нет глубины, устарело) — без кода, как было.
/// Принимает: как sell_value. Возвращает: как sell_value и стакан котировки биржи (ревью п. 3: ордер первой попытки
/// считает худшую цену по нему — trade_seen; None — DEX).
pub async fn sell_quote(
    core: &Core,
    acc: Option<&DexAccountId>,
    v: &VenueId,
    a: &Asset,
    qty: Decimal,
) -> Result<(Decimal, Quote, Option<super::exec_book::Book>), OpError> {
    sell_quote_of(core, acc, v, a, &crate::core::types::Cash::Base, qty, None)
        .await
        .map(|(_, quote)| quote)
}

type SellQuote = (Decimal, Quote, Option<super::exec_book::Book>);

/// Как sell_quote; `deal` — id сделки, чьи монеты продаются (t78: признак продажи выхода несёт его адаптеру —
/// gateway/exit_scope.rs; None — оценка не продажи сделки). Возвращает также адаптер для локальной проверки правил.
pub(super) async fn sell_quote_of(
    core: &Core,
    acc: Option<&DexAccountId>,
    v: &VenueId,
    a: &Asset,
    cash: &crate::core::types::Cash,
    qty: Decimal,
    deal: Option<&str>,
) -> Result<(Arc<dyn Venue>, SellQuote), OpError> {
    sell_quote_source(core, acc, v, a, cash, qty, deal, None).await
}

/// A manual preview can request a new CEX book directly without replacing the live execution cache.
#[allow(clippy::too_many_arguments)]
pub(super) async fn sell_quote_source(
    core: &Core,
    acc: Option<&DexAccountId>,
    v: &VenueId,
    a: &Asset,
    cash: &crate::core::types::Cash,
    qty: Decimal,
    deal: Option<&str>,
    preview_book: Option<super::exec_book::Book>,
) -> Result<(Arc<dyn Venue>, SellQuote), OpError> {
    sell_quote_unit(core, acc, v, a, cash, qty, deal, preview_book, None).await
}

/// Валюта, чьего курса у сделки нет: выручку в валюту сети не перевести, и сам курс не появится. None — курс есть или не нужен. Ошибок нет.
fn unwritten(v: &VenueId, cash: &crate::core::types::Cash, unit: Option<&crate::core::types::Unit>) -> Option<String> {
    use crate::core::types::Cash;
    match (unit, cash) {
        (None, Cash::Base) => None,
        (None, Cash::Named(t)) => Some(t.to_string()),
        (None, Cash::Token(x)) => Some(x.0.to_string()),
        (Some(u), _) => u.name(v, cash).and_then(|n| u.rates.ratio(v, n)).err().map(|no| no.cur),
    }
}

/// То же в валюте сети сделки (решение 770): выручка, затраты и котировка — через K её входа, в стакане ответа обе цены — `unit` и `own`.
/// `unit` None — валюта одна. Ошибки: как у sell_quote; курс сделки не записан — NotConfigured до запроса: без повтора, причина человеку.
#[allow(clippy::too_many_arguments)]
pub async fn sell_quote_unit(
    core: &Core,
    acc: Option<&DexAccountId>,
    v: &VenueId,
    a: &Asset,
    cash: &crate::core::types::Cash,
    qty: Decimal,
    deal: Option<&str>,
    preview_book: Option<super::exec_book::Book>,
    unit: Option<&crate::core::types::Unit>,
) -> Result<(Arc<dyn Venue>, SellQuote), OpError> {
    sell_quote_miss(core, acc, v, a, cash, qty, deal, preview_book, unit).await.map_err(|no| no.e)
}

type MissQuote = Result<(Arc<dyn Venue>, SellQuote), super::sell_for::Miss>;

/// sell_quote_miss монет сделки `deal` — в куче. Собирается здесь, а не в кадре quote_in: там место под неё занимало бы стек всё время котировки (tests/core_exec_range_stack.rs).
#[allow(clippy::too_many_arguments)]
fn sell_quote_boxed<'a>(
    core: &'a Core,
    acc: Option<&'a DexAccountId>,
    v: &'a VenueId,
    a: &'a Asset,
    cash: &'a crate::core::types::Cash,
    qty: Decimal,
    deal: &'a str,
    unit: Option<&'a crate::core::types::Unit>,
) -> std::pin::Pin<Box<dyn Future<Output = MissQuote> + Send + 'a>> {
    Box::pin(sell_quote_miss(core, acc, v, a, cash, qty, Some(deal), None, unit))
}

/// То же; отказ — с пометкой, дело ли в самой валюте продажи (sell_for.rs Miss): пути, глубины или курса нет.
#[allow(clippy::too_many_arguments)]
async fn sell_quote_miss(
    core: &Core,
    acc: Option<&DexAccountId>,
    v: &VenueId,
    a: &Asset,
    cash: &crate::core::types::Cash,
    qty: Decimal,
    deal: Option<&str>,
    preview_book: Option<super::exec_book::Book>,
    unit: Option<&crate::core::types::Unit>,
) -> MissQuote {
    use super::sell_for::Miss;
    if let Some(cur) = unwritten(v, cash, unit) {
        let venue = crate::notify::human::venue(&v.0);
        let e = OpError::not_configured(format!(
            "курсы сделки не записаны ({cur} на {venue}) — продайте вручную или заберите сделку"
        ));
        return Err(Miss { e, no_way: true });
    }
    let x = core
        .inner
        .deps
        .gw
        .get_as(v, acc)
        .await
        .map_err(|e| OpError::keep_not_configured(&e, e.message.clone()))?;
    // Решение 238: котировка исполнения у биржи — стакан для ордера (exec_book.rs): тот же снимок и та же мера
    // свежести, что у худшей цены ордера (worst.rs); стакан потока устарел — снимок REST. У DEX — котировка для
    // исполнения (gateway/patience.rs exec_scope), как раньше.
    // Решение 211: площадке — её тикер монеты; ответ — обратно в монету ядра.
    let (q, book) = if kind(core, v)? == VenueKind::Cex {
        let b = match preview_book {
            Some(book) => book,
            // Решение 751: не хватило обычного — самый полный.
            None => Box::pin(super::deep_book::book(core, v, a, cash, qty)).await?,
        };
        // Память стакана ордера курсов не знает: у каждой сделки они свои. Валюта одна — тот же стакан.
        let b = match unit {
            None => b,
            Some(_) => super::exec_book::Book {
                // Нет K — тем же кодом, что у DEX ниже: без повтора, причина человеку.
                snap: b.snap.within(unit).map_err(|e| OpError::not_configured(format!("{}: {e}", v.0)))?,
                rest: b.rest,
            },
        };
        let q = b
            .snap
            .price(qty)
            .await
            .map_err(|e| OpError::keep_not_configured(&e, format!("{}: {}", v.0, e.message)))?;
        (q, Some(b))
    } else {
        let on = super::venue_ticker::on_venue(core, a, v);
        // Решение 247, п. В: оценка продажи монет сделки — продажа выхода (пороги входа адаптер не применяет).
        let ask = super::ask::Ask::of_coin(x.as_ref(), on, cash, unit);
        let exit = crate::gateway::exit_scope::scope(deal, ask.price(Side::Sell, qty));
        let q = crate::gateway::patience::exec_scope(exit).await.map_err(|e| Miss {
            // Не настроена сама валюта продажи (её нет в промежуточных монетах сети) — тоже дело в ней.
            no_way: e.code == ErrorCode::NoRoute || (e.code == ErrorCode::NotConfigured && matches!(cash, crate::core::types::Cash::Token(_))),
            e: OpError::keep_not_configured(&e, format!("{}: {}", v.0, e.message)),
        })?;
        (q, None)
    };
    let q = super::venue_ticker::quote_back(core, a, v, q);
    if q.fillable_qty < qty {
        let mut reason = format!("{}: глубины хватает на {} из {qty}", v.0, q.fillable_qty);
        if let Some(b) = &book {
            let source = match (b.snap.asked(), b.rest) {
                (Some(_), _) => "полный стакан REST",
                (_, true) => "REST",
                _ => "кэш адаптера",
            };
            let last_bid = b
                .snap
                .own()
                .filter(|_| q.fillable_qty > Decimal::ZERO)
                .and_then(|snapshot| snapshot.deepest(Side::Sell, q.fillable_qty));
            let price = last_bid.map_or_else(|| "нет".to_owned(), |p| p.to_string());
            reason.push_str(&format!(
                " {}; источник: {source}, крайняя цена доступной части: {price}; \
                 для {} монет глубины нет, лимитная цена полной продажи не определена; {}",
                a.ticker,
                qty - q.fillable_qty,
                super::deep_book_text::text(core, v, a, cash, q.fillable_qty, qty)
            ));
        }
        return Err(Miss { e: OpError::from(reason), no_way: true });
    }
    let quote = match unit {
        Some(u) => u.d().to_string(),
        None => crate::settings::venue_quotes::base(&core.inner.deps.settings, At { venue: Some(&v.0), coin: None })
            .map_err(|e| OpError::keep_not_configured(&e, e.message.clone()))?,
    };
    let cex: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    let priced: Vec<_> = q.costs.iter().filter(|c| !c.in_price).cloned().collect();
    let rates = convert::rates(
        &core.inner.deps,
        &cex,
        vec![quote],
        &a.ticker,
        q.avg_price,
        &priced,
        unit,
    )
    .await?;
    // Аудит Base/Ethereum (28.11.2026): выручка в монете площадки (у base_dex — USDC) идёт в решения рядом с
    // деньгами в USDT — пересчёт в единицу учёта по живому курсу конверсии (ledger_rate.rs). В монете площадки —
    // выручка и затраты в её монете и в монете сделки (по цене котировки); прочие валюты convert уже дал в USDT.
    // Монета площадки = единица учёта (BSC) — курс 1, итог тот же, что раньше.
    let mut here = qty * q.avg_price;
    let mut other = Decimal::ZERO;
    for c in q.costs.iter().filter(|c| !c.in_price) {
        let amount = convert::to_usdt(c, &rates)?;
        if rates.prices.contains_key(&c.asset) {
            other += amount;
        } else {
            here -= amount;
        }
    }
    let net = here - other;
    Ok((x, (net, q, book)))
}
