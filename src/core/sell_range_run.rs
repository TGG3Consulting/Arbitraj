//! Файл: core/sell_range_run.rs
//! Что делает: решение 268 — исполнение ветки «лимитный ордер продажи отклонён: цена вне диапазона биржи» (когда идти в
//! ветку и что делать — core/sell_range.rs): отметки сделки по площадке (Deal.range: market, stuck), свежая котировка
//! (trade_ops::deal_quote → exec_book.rs: память, если свежая, иначе REST), строка хронологии, журнал core.sell_range и
//! уведомление deal.sell_market_range (журнал и уведомление — ПОСЛЕ рыночного ордера: до него только запись сделки с
//! отметкой, ревью 2),
//! рыночный ордер биржи (trade_ops::trade_seen с признаком market → контракт trade_market_sell) или переход в режим
//! застрявшей монеты. Все будущие ветки собираются в коробки в отдельных не-async функциях: состояние ветки не занимает
//! место в задаче продажи sell.rs и в задачах, которые её вкладывают (stuck.rs, relay.rs) — глубина стека у продажи
//! без этой ветки не растёт (замер — docs/ROADMAP.md, «Техдолг»).
//! Решение 415 (t200): котировка и рыночный ордер ветки — под своим ходом очереди продажи счёта (sell_turn.rs; ход
//! лимитного ордера sell.rs к этому моменту снят), ход снимается сразу после итога рыночного ордера.
//! Решение 661: по свежему стакану ветка снова считает часть (sell_split::cut): есть хорошая часть с ценой выше
//! отклонённой — запасной ордер лимитный IOC на неё, а не рыночный на всё; не выше — ордера нет (обычная продажа — раз в
//! режим застрявшей монеты, прочие — алерт). Рыночный — не больше отклонённого количества. У «Продать и перегнать» под
//! пределом части рыночный — только если дешёвых уровней нет, иначе снова оценка площадок. У остатка условие — на его
//! себестоимости. Запасной ордер на площадку по-прежнему один, лимитный он или рыночный.
//! Кто вызывает: core/sell.rs (run_lot — после wanted); run и branch — та же ветка без части (тесты решения 268).
//! От чего зависит: sell_split.rs, sell_rest.rs, relay_part.rs, sell_range.rs (decide, Act, Outcome), trade_ops.rs (deal_quote, trade_seen), sell.rs (profitable,
//! BUTTON), stuck.rs (handle — через sell_loop.rs / sell_next.rs, решение 389), deal_gas.rs, ledger.rs, exec_book.rs, stuck_reason.rs, op_error.rs, deps.rs,
//! sell_turn.rs, sell_turn_fresh.rs.
//! Настройки: нет (включатель sell.market_on_price_range читает sell_range.rs).

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Quote, Side, TradeResult};
use crate::gateway::errors::ErrorCode;
use crate::notify::human::{self as h, Msg};
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;
use super::sell_here_ok::{Cond, holds};
use super::sell_range::{Act, Fresh, Marks, Outcome, Rule, decide, marks};
use super::sell_rest::Own;
use super::sell_split::{Cut, Lot, Way};
use super::stuck_reason::StuckReason;

/// Отклонённый лимитный ордер: его котировка и худшая цена (None — до расчёта цены не дошло). Нужны кнопке человека,
/// когда свежей котировки нет: рыночный ордер уходит по ним (цена — только оценка суммы у адаптера).
#[derive(Clone, Copy)]
pub struct Prev<'a> {
    pub q: &'a Quote,
    pub worst: Option<crate::core::types::OwnPx>,
}

/// Чем кончилась ветка для sell.rs (решение 661).
pub enum After {
    /// Сделка ушла в режим застрявшей монеты — продаже делать больше нечего.
    Gone,
    /// «Продать и перегнать»: ордера нет — снова оценка площадок.
    Relay,
    /// Итог — в `res`; часть запасного ордера, если он был на часть.
    Here(Option<Box<Lot>>),
}

/// Итог тела ветки: как раньше, часть запасного ордера, «снова оценка площадок».
pub struct Done {
    out: Outcome,
    lot: Option<Box<Lot>>,
    relay: bool,
}

impl From<Outcome> for Done {
    fn from(out: Outcome) -> Self {
        Done {
            out,
            lot: None,
            relay: false,
        }
    }
}

/// Что делает: ветка решения 268 без части — как run_lot. Возвращает: true — сделка ушла в режим застрявшей монеты
/// (он уже отработал здесь); false — итог в `res`. Ошибок нет.
#[inline(never)]
pub fn run<'a>(
    core: &'a Core,
    deal: &'a mut Deal,
    res: &'a mut Result<TradeResult, OpError>,
    why: &'a str,
    rule: Rule,
    q: &'a Quote,
    seen: &'a Option<super::trade_ops::Worst>,
) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
    let job = run_lot(core, deal, res, why, rule, q, seen, None);
    Box::pin(async move { matches!(job.await, After::Gone) })
}

/// Что делает: ветка решения 268 (вызывать только при wanted): свежая котировка, решение (sell_range::decide), отметка
/// сделки на площадке, строка хронологии и журнал core.sell_range, уведомление deal.sell_market_range и запасной ордер.
/// Принимает: ядро, сделку (отметки, хронология и газ пишутся в неё), итог лимитного ордера `res` (Err — отказ биржи;
/// в него же кладётся итог ветки: факт запасного ордера или ошибка, с которой sell.rs идёт дальше как с ошибкой
/// продажи), причину продажи (для текста), условие продажи, котировку и худшую цену отклонённого лимитного ордера, его
/// количество (решение 661; None — всё). Возвращает: After. Ошибок нет.
///
/// Будущее сразу в коробке и собирается в отдельной функции (не async), итог пишется в уже существующее место `res`:
/// состояние ветки не занимает место в задаче продажи sell.rs и в задачах, которые её вкладывают, — у продажи без этой
/// ветки глубина стека не растёт.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn run_lot<'a>(
    core: &'a Core,
    deal: &'a mut Deal,
    res: &'a mut Result<TradeResult, OpError>,
    why: &'a str,
    rule: Rule,
    q: &'a Quote,
    seen: &'a Option<super::trade_ops::Worst>,
    sent: Option<Decimal>,
) -> Pin<Box<dyn Future<Output = After> + Send + 'a>> {
    Box::pin(async move {
        let Err(e) = &*res else {
            return After::Here(None);
        };
        let e = e.clone();
        let prev = Prev {
            q,
            worst: seen.as_ref().map(|w| w.price),
        };
        let done = branch_lot(core, deal, &e, why, rule, prev, sent).await;
        match done.out {
            Outcome::Sold(r) => *res = Ok(*r),
            Outcome::Failed(x) => *res = Err(x),
            // Как sell::sell_or_stuck при «невыгодно»; сделка — копией: продажа после этого завершается.
            Outcome::Stuck(reason) => {
                stuck(core, deal.clone(), reason).await;
                return After::Gone;
            }
        }
        if done.relay {
            return After::Relay;
        }
        After::Here(done.lot)
    })
}

/// Тело ветки без части (как branch_lot). Принимает: как run, отказ биржи — `e`. Возвращает: Outcome. Ошибок нет.
pub async fn branch(
    core: &Core,
    deal: &mut Deal,
    e: &OpError,
    why: &str,
    rule: Rule,
    prev: Prev<'_>,
) -> Outcome {
    branch_lot(core, deal, e, why, rule, prev, None).await.out
}

/// Решение 661: свежая котировка глазами сделки — часть или всё; у остатка убыток — на его себестоимости. Принимает:
/// ядро, сделку, сколько монет, выручку за них. Возвращает: None — себестоимость остатка не известна. Ошибок нет.
fn fresh_of(core: &Core, deal: &Deal, n: Decimal, v: Decimal) -> Option<Fresh> {
    let loss_pct = match super::sell_rest::loss(core, deal, n, v) {
        None => deal.loss_pct_if(v),
        Some(Own::Pct(l)) => l,
        Some(Own::Unknown) => return None,
    };
    Some(Fresh {
        profitable: holds(core, deal, Cond::Profitable, n, v),
        loss_pct,
    })
}

/// Тело ветки: решение и запасной ордер. Принимает: как run_lot, отказ биржи — `e`. Возвращает: Done. Ошибок нет.
async fn branch_lot(
    core: &Core,
    deal: &mut Deal,
    e: &OpError,
    why: &str,
    rule: Rule,
    prev: Prev<'_>,
    sent: Option<Decimal>,
) -> Done {
    let head =
        format!("Биржа отклонила лимитный ордер продажи: цена вне разрешённого диапазона ({e})");
    // Решение 415: свой ход очереди продажи счёта (ход лимитного ордера sell.rs снят с его итогом): котировка не раньше
    // прошлой продажи ключа, запасной ордер — под тем же ходом; без ордера ход снимается сразу.
    let mut turn = Box::pin(super::sell_turn::take(&deal.at, deal.held_asset())).await;
    let quote = quote_boxed(core, deal, &mut turn).await;
    let quote = match rule {
        Rule::Entry | Rule::MaxLoss(_) => {
            Box::pin(super::sell_turn_fresh::settled(core, deal, quote)).await
        }
        _ => quote,
    };
    // Решение 661: часть — по свежему стакану; «Продать сейчас» продаёт всё, как раньше.
    let split = super::relay_part::split(deal);
    let cut = match (&quote, rule) {
        (Ok(x), Rule::Entry | Rule::MaxLoss(_)) => {
            super::sell_split::cut(core, deal, x, Way::Auto).await
        }
        (Ok(x), _) if split => super::sell_split::cut(core, deal, x, Way::Button).await,
        _ => Cut::Kept,
    };
    let clean = matches!(cut, Cut::Whole);
    let mut lot = None;
    let mut fresh = None;
    let quote = quote.map(|(full, q, b)| {
        let (v, n, q, cash, part) = cut.plan(deal, full, q);
        fresh = fresh_of(core, deal, n, v);
        lot = part;
        // Дальше — только выручка ордера: оценка хвоста нужна лишь условию.
        (cash, q, b)
    });
    let act = decide(e.code, e.sent, true, true, rule, marks(deal), fresh);
    // Решение 661: часть годится, только если её цена выше отклонённой.
    let better = lot
        .as_ref()
        .is_none_or(|l| prev.worst.is_none_or(|w| l.price > w));
    if act == Act::Market && ((split && lot.is_none() && !clean) || !better) {
        drop(turn);
        let relay = split;
        // Обычная продажа — один раз на площадку в режим застрявшей монеты, как при «невыгодно».
        let stuck = rule == Rule::Entry && !marks(deal).stuck;
        let next = match (relay, stuck) {
            (true, _) => "снова оценка площадок",
            (_, true) => "режим застрявшей монеты",
            _ => "ордера нет",
        };
        let text = format!(
            "{head}. По свежему стакану продать дороже отклонённой цены нечего, остальное ниже цены покупки — {next} \
             (решения 268, 661)"
        );
        if stuck {
            deal.mark_range_stuck(deal.at.clone());
        }
        note(core, deal, text).await;
        let out = if stuck {
            Outcome::Stuck(StuckReason::Unprofitable)
        } else {
            Outcome::Failed(e.clone())
        };
        return Done {
            out,
            lot: None,
            relay,
        };
    }
    // Рыночный ордер: по свежей котировке; у кнопки без неё — по отклонённому лимитному ордеру (given — его цена).
    let (value, q, book, given) = match (act, quote) {
        (Act::Market, Ok((v, q, b))) => (Ok(v), q, b, None),
        (Act::Market, Err(err)) if prev.worst.is_some() => {
            (Err(err.message), prev.q.clone(), None, prev.worst)
        }
        (Act::Stuck, quote) => {
            drop(turn);
            deal.mark_range_stuck(deal.at.clone());
            let (what, why) = match quote {
                Ok((v, _, _)) => (
                    format!("По стакану продажа здесь невыгодна (оценка выручки {v})"),
                    StuckReason::Unprofitable,
                ),
                Err(err) => (
                    format!("Котировку продажи получить нельзя: {err}"),
                    StuckReason::NoQuote(err.message),
                ),
            };
            let text = format!("{head}. {what} — режим застрявшей монеты (решение 268)");
            note(core, deal, text).await;
            return Outcome::Stuck(why).into();
        }
        (_, Err(err)) => {
            drop(turn);
            let m = format!("{e} — рыночная продажа невозможна: нет котировки ({err})");
            let text = format!("{head}. Котировки нет: {err} — рыночного ордера нет (решение 268)");
            note(core, deal, text).await;
            return Outcome::Failed(OpError {
                message: m,
                ..e.clone()
            })
            .into();
        }
        (_, Ok((v, _, _))) => {
            drop(turn);
            let text = format!(
                "{head}. {} — рыночного ордера нет (решение 268)",
                unmet(rule, marks(deal), fresh, v)
            );
            note(core, deal, text).await;
            return Outcome::Failed(e.clone()).into();
        }
    };
    let src = match &book {
        Some(b) => {
            let age = b
                .snap
                .own()
                .map(|x| (chrono::Utc::now() - x.at()).num_milliseconds());
            let age = age.map_or("неизвестен".to_string(), |a| format!("{a} мс"));
            let rest = if b.rest { ", снимок REST" } else { "" };
            format!("По стакану (возраст {age}{rest})")
        }
        None => "Свежей котировки нет".to_string(),
    };
    let verdict = met(rule, fresh, why);
    let estimate = match &value {
        Ok(v) => format!("оценка выручки {v} {} (средняя {})", deal.cash.as_ref().map_or("USDT", |c| c.unit.as_str()), q.avg_price),
        Err(err) => format!("оценки нет: {err}"),
    };
    let what = match &lot {
        Some(l) => format!(
            "продаём часть {} из {} лимитным ордером не дешевле {} (решения 268, 661)",
            l.qty, deal.qty, l.price
        ),
        None => "продаём рыночным ордером (решение 268)".to_string(),
    };
    let text = format!("{head}. {src} — {verdict}: {estimate} — {what}");
    // Ревью 2: между проверкой условия по котировке и рыночным ордером (предела цены у него нет) — только запись
    // сделки с отметкой (она нужна ДО ордера: один рыночный ордер на площадку). Журнал и Telegram — после ордера.
    deal.mark_range_market(deal.at.clone());
    deal.note(text.clone());
    super::ledger::save(core, deal).await;
    let v = deal.at.clone();
    let (mut seen, mut gas) = (None, Vec::new());
    // Решение 661: рыночный — не больше отклонённого количества; лимитный на часть — не дешевле её нижней цены.
    let whole = super::relay_part::qty(deal);
    let (n, given) = match &lot {
        Some(l) => (l.qty, Some(l.price)),
        None => (sent.map_or(whole, |s| s.min(whole)), given),
    };
    let market = lot.is_none();
    let res = market_order(
        core,
        deal,
        (&q, n, market),
        book,
        given,
        &mut seen,
        &mut gas,
    )
    .await;
    // Решение 415: итог рыночного ордера — ход снимается (журнал, уведомление и продолжения — без очереди).
    turn.done(core, deal, q.route.as_ref(), &res);
    super::deal_gas::charge(core, deal, &v, &mut gas).await;
    journal(core, deal, &text).await;
    // Уведомление — по факту: ордер ушёл на биржу (исполнен или итог неизвестен); не ушёл / отклонён — обычный алерт.
    if res.as_ref().map_or_else(|m| m.sent, |_| true) {
        announce(core, deal, e, &verdict, &value, market).await;
    }
    let kind = if market {
        "Рыночный ордер"
    } else {
        "Лимитный ордер на часть"
    };
    let out = match res {
        Ok(r) => {
            deal.note(format!(
                "{kind} продажи исполнен: {} по средней {} (решение 268)",
                r.filled_qty, super::quote_unit::px(&r)
            ));
            Outcome::Sold(Box::new(r))
        }
        // Площадка рыночную продажу не умеет — как раньше: алерт по исходному отказу, с причиной.
        Err(m) if m.code == Some(ErrorCode::NotApplicable) => Outcome::Failed(OpError {
            message: format!("{e} — рыночная продажа невозможна: {m}"),
            ..e.clone()
        }),
        Err(m) => Outcome::Failed(OpError {
            message: format!(
                "{} продажи после отказа «цена вне диапазона»: {m}",
                kind.to_lowercase()
            ),
            ..m
        }),
    };
    Done {
        out,
        lot,
        relay: false,
    }
}

/// Какое условие выполнено на свежей котировке — словами (хронология и Telegram). Принимает: условие продажи, свежую
/// котировку, причину продажи (у режима — в ней его порог и настройка). Ошибок нет.
fn met(rule: Rule, fresh: Option<Fresh>, why: &str) -> String {
    match (rule, fresh) {
        // Процент — тем же расчётом, что в алерте с кнопками (Deal::loss_pct_if → human::sale_now).
        (Rule::Button, Some(f)) => {
            let (k, v) = h::sale_now(f.loss_pct);
            format!("кнопка человека — без проверки порогов; {k}: {v}")
        }
        (Rule::Button, None) => "кнопка человека — без проверки порогов".to_string(),
        (Rule::MaxLoss(max), Some(f)) if !max.is_zero() => format!(
            "условие режима застрявшей монеты выполнено и на свежей котировке — {} (решено продать: {why})",
            h::loss_vs_max(f.loss_pct, max, true)
        ),
        (Rule::MaxLoss(_), _) => {
            format!(
                "условие режима застрявшей монеты «{why}» выполнено и на свежей котировке — продажа выгодна"
            )
        }
        _ => "продажа выгодна".to_string(),
    }
}

/// Почему рыночного ордера нет, хотя котировка есть, — словами. Принимает: условие, отметки, свежую котировку, оценку
/// выручки. Ошибок нет.
fn unmet(rule: Rule, m: Marks, fresh: Option<Fresh>, value: Decimal) -> String {
    match (rule, fresh) {
        _ if m.market => {
            "Рыночный ордер на этой площадке в этой сделке уже отправлялся".to_string()
        }
        (Rule::MaxLoss(max), Some(f)) if !max.is_zero() => format!(
            "По свежей котировке {} (оценка выручки {value})",
            h::loss_vs_max(f.loss_pct, max, false)
        ),
        _ => format!("По свежей котировке продажа невыгодна (оценка выручки {value})"),
    }
}

/// Уведомление deal.sell_market_range (решение 268, п. 7): биржа отклонила ордер по цене, какое условие проверено по
/// стакану, оценка выручки, отправлен рыночный ордер (шлётся ПОСЛЕ ордера — ревью 2). Принимает: ядро, сделку, отказ биржи, условие словами, оценку
/// выручки (Err — оценки нет, причина), рыночный ли ордер (решение 661: нет — лимитный на часть). Ошибок нет.
async fn announce(
    core: &Core,
    deal: &Deal,
    e: &OpError,
    verdict: &str,
    value: &Result<Decimal, String>,
    market: bool,
) {
    let (title, does) = if market {
        (
            "Биржа отклонила ордер по цене — отправлен рыночный ордер",
            "отправил рыночный ордер продажи на биржу (один раз); итог — отдельным сообщением",
        )
    } else {
        (
            "Биржа отклонила ордер по цене — отправлен лимитный ордер на часть",
            "отправил лимитный ордер на годную часть (один раз), остаток оценит заново; итог — отдельным сообщением",
        )
    };
    let estimate = match value {
        Ok(v) => h::usd(*v),
        Err(err) => format!("оценки нет: {err}"),
    };
    let text = Msg::new(h::WARN, title)
        .card(super::deal_card::card(deal))
        .reason(&e.message)
        .kv("Условие", verdict)
        .kv("Оценка выручки", estimate)
        .kv("Что бот делает", does)
        .id(&deal.id)
        .render();
    core.inner
        .deps
        .notify("deal.sell_market_range", Some(&deal.at.0), &text)
        .await;
}

/// Режим застрявшей монеты после ветки (stuck::handle, как sell::sell_or_stuck) — будущее в коробке, собранное вне
/// кадра ветки (глубина стека). Решение 389: продолжением цикла sell_loop.rs (sell_next::stuck, без risk_count::auto —
/// как было): после него run возвращает true и sell.rs сразу выходит — хвостовой вызов. Принимает: ядро, сделку,
/// причину. Ошибок нет.
#[inline(never)]
fn stuck<'a>(
    core: &'a Core,
    deal: Deal,
    why: StuckReason,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(super::sell_loop::hop(super::sell_next::stuck(
        core, deal, why, false,
    )))
}

/// Свежая котировка продажи сделки (trade_ops::deal_quote; решение 415 — под ходом очереди, sell_turn_fresh.rs) —
/// будущее в коробке, собранное вне кадра ветки (глубина стека). Принимает: ядро, сделку, ход. Возвращает и ошибки:
/// как deal_quote.
#[inline(never)]
fn quote_boxed<'a>(
    core: &'a Core,
    deal: &'a Deal,
    turn: &'a mut super::sell_turn::Turn,
) -> Pin<Box<dyn Future<Output = Quoted> + Send + 'a>> {
    // Решение 770: рыночный ордер у площадки один — только в своей паре сделки.
    let own = move || super::trade_ops::own_quote(core, deal);
    Box::pin(super::sell_turn_fresh::quote_with(core, deal, turn, super::sell_turn_fresh::Use::Sale, own))
}

/// Итог котировки продажи: (выручка чистыми, котировка, стакан котировки биржи).
type Quoted = Result<(Decimal, Quote, Option<super::exec_book::Book>), OpError>;

/// Запасной ордер продажи (trade_ops::trade_seen; решение 661: рыночный или лимитный на часть) — будущее в коробке,
/// собранное вне кадра ветки (глубина стека). Принимает: ядро, сделку, (котировку, количество, рыночный ли), её стакан (худшая цена запроса — по
/// нему; None у кнопки без свежей котировки — тогда `given`: худшая цена отклонённого лимитного ордера; у лимитного `given` —
/// нижняя цена части), место для
/// худшей цены и газа вне итога. Возвращает и ошибки: как trade_seen.
#[inline(never)]
fn market_order<'a>(
    core: &'a Core,
    deal: &'a Deal,
    (q, qty, market): (&'a Quote, Decimal, bool),
    book: Option<super::exec_book::Book>,
    given: Option<crate::core::types::OwnPx>,
    seen: &'a mut Option<super::trade_ops::Worst>,
    gas: &'a mut Vec<super::deal_gas::Wasted>,
) -> Pin<Box<dyn Future<Output = Result<TradeResult, OpError>> + Send + 'a>> {
    // Решение 413: продажа — под общим доступом к счёту (credit_lock.rs), проданное сразу в учёте памяти.
    // Решение 770: пара — та же, что у котировки (trade_ops.rs deal_quote).
    Box::pin(async move {
        let cash = super::deal_cash::sold_at(deal);
        let trade = super::trade_ops::trade_seen(
            core,
            &deal.id,
            &deal.at,
            deal.held_asset(),
            Side::Sell,
            qty,
            &cash,
            q.route.clone(),
            q.own_price().get(),
            given,
            None,
            book,
            seen,
            Some(gas),
            None,
            market,
        );
        super::credit_lock::selling(core, deal, trade).await
    })
}

/// Строка в хронологию сделки (с сохранением) и в журнал core.sell_range. Ошибок нет.
async fn note(core: &Core, deal: &mut Deal, text: String) {
    deal.note(text.clone());
    super::ledger::save(core, deal).await;
    journal(core, deal, &text).await;
}

/// Строка в журнал core.sell_range. Принимает: ядро, сделку, текст. Ошибок нет.
async fn journal(core: &Core, deal: &Deal, text: &str) {
    core.inner
        .deps
        .log(
            Level::Warn,
            "core.sell_range",
            Some(&deal.at.0),
            format!("{}: {text}", deal.id),
            None,
        )
        .await;
}
