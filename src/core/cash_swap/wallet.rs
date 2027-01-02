//! Файл: core/cash_swap/wallet.rs
//! Что делает: решение 770, проект 6.4 — обмен валюты возврата R на валюту сети кошельком сделки на DEX. Это обычная продажа токена R за основную валюту площадки: те
//! же котировка, допуск, каналы (в сети с закрытыми каналами — только они) и поиск исхода; ID операции — «<сделка>x<n>» (relay_owner.rs).
//! - Обмен деньгам не срочный, а место в очереди кошелька одно (venues/bsc_dex/wallet/nonce.rs). Поэтому транзакция уходит, только если очередь свободна и у
//!   кошелька нет сделок на покупке, в переводе и в продаже (busy) — смотрим в самом конце, перед отправкой. Разрешение (approve) — отдельной транзакцией и после
//!   такой же проверки: пришедшая между ними сделка идёт первой.
//! - Газ и чаевые больше того, что даст обмен, — его нет: деньги остаются в R и держатся, человеку сказано один раз.
//! - Не вошла и газа не стоила — повтор после паузы опроса. Откат за газ: первый — такой же повтор, второй подряд — бот сам больше не шлёт, продолжит человек.
//! - Исход неизвестен — только поиск, второго обмена нет. Строка попыток кошелька пишется без ожидания базы (exec/restart_row.rs), поэтому «строки нет» не значит
//!   «не отправляли»: человек, поиск идёт дальше.
//! - Траты: газ самой транзакции приходит комиссией итога (settle.rs); чаевые, разрешение и газ сорванных попыток — deal_gas.rs charge_closed. Каждая — одним путём.
//!
//! Кто вызывает: run.rs. От чего зависит: ask.rs, worst.rs, cash_route.rs (known_mid), registry_chains.rs (cash_of), deal_gas.rs, dex_account.rs, outcome_resolve.rs
//! (definitive), send.rs, resolve.rs (Hunt), settle.rs, visible.rs.
//! Настройки: dex.intermediate_tokens, exec.dex_slippage_pct (через worst.rs), risk.outcome_poll_s, risk.outcome_max_s.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::ask::Ask;
use crate::core::cash_return_state::converting::WaitFor;
use crate::core::cash_return_state::{Change, Swap, commit};
use crate::core::deal::{Deal, Step};
use crate::core::deal_gas::{self, Wasted};
use crate::core::engine::{Core, lk};
use crate::core::types::{Asset, Cash, ChainTx, CostKind, DexAccountId, Quote, Side, TradeRequest, TradeResult, TxOutcome, VenueId, WalletQueueState};
use crate::core::{cash_rate, cash_route, deal_cash, dex_account, fills, outcome_resolve, proceeds_pot, registry_chains, relay_owner, worst};
use crate::gateway::contract::Venue;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::pending::PendingRef;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::resolve::{Hunt, SEARCH, ask};
use super::run::{Key, LOG, Local, call, edit, poll, read, rest, same};
use super::send::{self, Stop, later};
use super::wake::{Event, Ticket};
use super::{settle, visible};

/// Чем и на чьи деньги меняем.
struct Desk {
    x: Arc<dyn Venue>,
    acc: Option<DexAccountId>,
    deal: Deal,
    /// Токен R в сети сделки.
    asset: Asset,
}

impl Desk {
    /// Токен для чтения остатка — по адресу: тикер у токенов не один. Ошибок нет.
    fn token(&self) -> String {
        self.asset.contract.map(|a| a.to_string()).unwrap_or_default()
    }
}

/// Готовый обмен.
struct Order {
    req: TradeRequest,
    /// Сколько ждём по худшей цене.
    expect: Decimal,
    /// Кошелёк ещё не давал разрешения на R.
    approve: bool,
}

/// Одна попытка: обмен с разбором ответа, разрешение или ожидание. Ошибок нет: следующий шаг записан в сделке.
pub(super) async fn attempt(core: &Core, key: &Key, c: &Change, local: &mut Local) {
    let acc = lk(&core.inner.deals).get(&key.deal).and_then(|d| d.dex_account.clone());
    let ticket = ticket(core, c, acc.as_ref());
    let desk = match desk(core, key, c).await {
        Ok(desk) => desk,
        Err(stop) => return send::rest(core, key, &ticket, stop).await,
    };
    // Занят — и котировки не спрашиваем; ещё раз — перед самой отправкой.
    if let Some(why) = busy(core, c, desk.acc.as_ref()) {
        return send::rest(core, key, &ticket, waits(core, c, desk.acc.as_ref(), why)).await;
    }
    let ready = {
        let turn = core.inner.swaps.turn(&c.at, &c.give);
        let _turn = turn.lock().await;
        match order(core, key, c, &desk).await {
            Ok(o) if o.approve && !local.approved => Ok((o, None)),
            Ok(o) => match busy(core, c, desk.acc.as_ref()) {
                Some(why) => Err(Some(waits(core, c, desk.acc.as_ref(), why))),
                None => match clear(core, key, c).await {
                    // Запись ID — под той же очередью: следующий обмен уже видит этот ордер и его деньги не возьмёт.
                    Ok(true) => send::record(core, key, c, &desk.x, (&o.req, &PendingRef::default()), o.expect).await.map(|sent| (o, Some(sent))),
                    Ok(false) => Err(None),
                    Err(stop) => Err(stop),
                },
            },
            Err(stop) => Err(Some(stop)),
        }
    };
    let stop = match ready {
        Ok((o, Some(sent))) => place(core, key, &desk, o, &sent, local).await,
        Ok((o, None)) => approve(core, key, c, &desk, &o.req, local).await,
        Err(stop) => stop,
    };
    match stop {
        None => {}
        Some(Stop::Finish(why)) => settle::finish(core, key, c, why).await,
        Some(stop) => send::rest(core, key, &ticket, stop).await,
    }
}

/// Новому обмену после ответа человека «прежнего не было» — ещё одна проверка прежнего, перед самой записью: между нажатием и ею он мог войти. Возвращает: нет — он есть или его снова не исключить: обмен
/// опять ждёт его (hand.rs back). Ошибки: сейчас не узнать — ждём, обмена нет.
pub(super) async fn clear(core: &Core, key: &Key, c: &Change) -> Result<bool, Option<Stop>> {
    use super::proof::{Proof, wallet};
    let Some(x) = super::hand::prior(core, key, c) else { return Ok(true) };
    let why = match wallet(core, key, &Change { step: x.sent.clone(), ..c.clone() }, &x.seen).await {
        Proof::Never { .. } => return Ok(true),
        Proof::Ask { seen, .. } if x.sure && seen.is_empty() => return Ok(true),
        Proof::Later(why) => return Err(Some(later(core, c, format!("прежний обмен проверяем ещё раз: {why}")))),
        Proof::There { id, .. } => format!("прежний обмен вошёл: {id}"),
        Proof::Ask { why, .. } => why,
    };
    super::hand::back(core, key, &x, &why).await;
    Ok(false)
}

/// Отметка событий обмена — брать до проверки. Ошибок нет.
fn ticket(core: &Core, c: &Change, acc: Option<&DexAccountId>) -> Ticket {
    let on: Vec<Event> = [money(c), Event::Pairs, Event::Secrets].into_iter().chain(acc.cloned().map(Event::Wallet)).collect();
    core.inner.swaps.ticket(&on)
}

fn money(c: &Change) -> Event {
    Event::Money(c.at.clone(), c.give.clone())
}

/// Кошелёк, сделка и токен. Ошибки: чего ждать.
async fn desk(core: &Core, key: &Key, c: &Change) -> Result<Desk, Stop> {
    let fail = |why: String| later(core, c, why);
    let deal = lk(&core.inner.deals).get(&key.deal).cloned();
    let deal = deal.ok_or_else(|| fail("сделки нет в учёте".into()))?;
    let main = crate::core::quote_unit::of(core, &c.at);
    if c.take != main {
        return Err(fail(format!("обмен на кошельке идёт только в {main}, а нужна {}", c.take)));
    }
    let chain = deal.direction.asset.chain.clone();
    let contract = registry_chains::cash_of(core, chain.as_ref(), &c.give).map_err(fail)?;
    let asset = Asset { ticker: c.give.clone(), chain, contract: Some(contract) };
    cash_route::known_mid(core, &c.at, &asset).map_err(fail)?;
    let acc = dex_account::of(core, &deal).map_err(fail)?;
    let x = dex_account::venue_of(core, &deal, &c.at).await.map_err(fail)?;
    Ok(Desk { x, acc, deal, asset })
}

/// Выручка кругов DEX ↔ DEX в этой валюте на том же кошельке — вся копилка: и ждущая своего обмена, и в уже идущем. Ошибок нет.
fn pot(core: &Core, c: &Change, desk: &Desk) -> Decimal {
    let pot = desk.acc.as_ref().and_then(|w| proceeds_pot::get(core, &proceeds_pot::key(&c.at, &w.0, &desk.asset)));
    pot.map_or(Decimal::ZERO, |p| p.total().0)
}

/// Монеты R открытых сделок этого кошелька: их купили, а не выручили. Ошибок нет.
fn coins(core: &Core, c: &Change, desk: &Desk) -> Decimal {
    let deals = lk(&core.inner.deals);
    let open = deals.values().filter(|d| !matches!(d.step, Step::Closed | Step::TakenOver) && d.at == c.at && ours(d, desk.acc.as_ref()));
    open.filter(|d| d.held_asset().contract == desk.asset.contract).map(|d| d.qty.max(Decimal::ZERO)).sum()
}

/// Этого ли кошелька сделка; кошелёк в записи не назван — считаем, что этого. Ошибок нет.
fn ours(d: &Deal, acc: Option<&DexAccountId>) -> bool {
    acc.is_none() || d.dex_account.is_none() || d.dex_account.as_ref() == acc
}

/// Почему транзакцию сейчас слать нельзя: очередь кошелька занята или у него сделка на покупке, в переводе или в продаже. None — можно. Только память. Ошибок нет.
fn busy(core: &Core, c: &Change, acc: Option<&DexAccountId>) -> Option<String> {
    {
        let m = crate::market_rd!(core.inner.market);
        match m.queues.get(&(c.at.clone(), acc.cloned())) {
            None | Some(WalletQueueState::Free) => {}
            Some(WalletQueueState::Busy { .. }) => return Some("кошелёк занят другой транзакцией".into()),
            Some(WalletQueueState::Halted { .. }) => return Some("очередь кошелька остановлена до ручной проверки".into()),
        }
    }
    let deals = lk(&core.inner.deals);
    let moves = |d: &Deal| matches!(d.step, Step::Buying | Step::Transfer | Step::Selling) && [&d.direction.buy_on, &d.direction.sell_on].contains(&&c.at);
    deals.values().any(|d| moves(d) && ours(d, acc)).then(|| "кошелёк занят сделкой".into())
}

/// Ожидание кошелька: до записи его сделки или паузы опроса — очередь о себе ждущим не сообщает.
fn waits(core: &Core, c: &Change, acc: Option<&DexAccountId>, why: String) -> Stop {
    let on = [Event::Pairs, Event::Secrets].into_iter().chain(acc.cloned().map(Event::Wallet)).collect();
    Stop::Wait(Box::new(Swap::Ready { why: Some(why) }), on, poll(core, &c.at))
}

/// Всё до записи ID. Ошибки: чего ждать; Stop::Finish — менять больше нечего.
async fn order(core: &Core, key: &Key, c: &Change, desk: &Desk) -> Result<Order, Stop> {
    let fail = |why: String| later(core, c, why);
    let row = desk.x.balance(&desk.token()).await.map_err(|e| fail(format!("балансы: {}", e.message)))?;
    let free = row.ok_or_else(|| fail(format!("кошелёк не знает токен {}", c.give)))?.free;
    let pot = pot(core, c, desk);
    let seen = (visible::of(core, &key.deal, c, desk.acc.as_ref(), free) - coins(core, c, desk) - pot).max(Decimal::ZERO);
    let sum = c.left().min(seen);
    if sum.is_zero() {
        if !c.given.is_zero() {
            return Err(Stop::Finish("своих денег в этой валюте на кошельке больше нет"));
        }
        let circles = if pot.is_zero() { String::new() } else { format!("; ещё {} на нём — выручка кругов", pot.normalize()) };
        let why = format!("на кошельке свободно {} {} из {}{circles}", seen.normalize(), c.give, c.left().normalize());
        return Err(send::poor(core, c, Swap::Ready { why: Some(why) }));
    }
    let q = Ask::of_coin(desk.x.as_ref(), desk.asset.clone(), &Cash::Base, None).price_own(Side::Sell, sum).await;
    let q = q.map_err(|e| fail(format!("котировка обмена: {}", e.message)))?;
    let qty = q.fillable_qty.min(sum);
    if qty <= Decimal::ZERO {
        return Err(fail("пулы сейчас не берут эту сумму".into()));
    }
    let gas = gas(core, c, desk, &q).await.map_err(|why| fail(format!("газ обмена не посчитать: {why}")))?;
    let got = qty * q.avg_price;
    if got <= gas {
        if !c.given.is_zero() {
            return Err(Stop::Finish("остаток не окупает газ и лежит на кошельке"));
        }
        let why = format!("обмен даст {}, а газ и чаевые — {}", h::amount(got, &c.take), h::amount(gas, &c.take));
        return Err(Stop::Wait(Box::new(Swap::Human { why, maybe_sent: false }), vec![money(c), Event::Pairs, Event::Secrets], None));
    }
    let worst = worst::worst_order(core, &c.at, &desk.asset, &Cash::Base, Side::Sell, qty, q.avg_price).await;
    let worst = worst.map_err(|e| fail(e.message))?.price;
    let id = relay_owner::relay_id(&key.deal, key.spot.no, &format!("x{}", c.n + 1));
    let req = TradeRequest {
        venue: c.at.clone(),
        asset: desk.asset.clone(),
        side: Side::Sell,
        qty,
        worst_price: worst,
        deal_id: id.clone(),
        route: q.route.clone(),
        // Не выход сделки: одна попытка, без внутренних повторов закрытой продажи.
        exit_position: false,
        remeasure: None,
        cash: Cash::Base,
        client_id: Some(id),
    };
    let approve = q.costs.iter().any(|x| x.kind == CostKind::ApproveGas && !x.amount.is_zero());
    Ok(Order { expect: qty * worst.get(), req, approve })
}

/// Газ, чаевые и прочее, чего в цене нет, — в валюте сети. Ошибки: цены газа нет.
async fn gas(core: &Core, c: &Change, desk: &Desk, q: &Quote) -> Result<Decimal, String> {
    let unit = cash_rate::unit_of_deal(core, &desk.deal);
    let mut all = Decimal::ZERO;
    for x in q.costs.iter().filter(|x| !x.in_price && !x.amount.is_zero()) {
        all += fills::usdt_in(core, &c.at, "", Decimal::ONE, x, unit.as_ref()).await?;
    }
    Ok(all)
}

/// Разрешение на R — своей транзакцией. Кошелёк занят — ждём. Дальше — новая попытка со свежей котировкой. Ошибок нет: чего ждать.
async fn approve(core: &Core, key: &Key, c: &Change, desk: &Desk, req: &TradeRequest, local: &mut Local) -> Option<Stop> {
    if let Some(why) = busy(core, c, desk.acc.as_ref()) {
        return Some(waits(core, c, desk.acc.as_ref(), why));
    }
    let answer = desk.x.dex_preapprove(req, 0).await;
    let spent = |what: &str, bnb: Option<Decimal>| bnb.filter(|x| !x.is_zero()).map(|bnb| Wasted { tx_hash: None, what: what.into(), kind: CostKind::ApproveGas, bnb });
    let (gas, fail): (Vec<Wasted>, _) = match answer {
        // Разрешения идут одной транзакцией с обменом или не нужны — их сделает он.
        Err(e) if e.code == ErrorCode::NotApplicable => (vec![], None),
        Ok(bnb) => (spent("approve обмена", bnb).into_iter().collect(), None),
        Err(e) => {
            // approve_gas — разрешения, вошедшие до этого; газ самого откатившегося — в факте транзакции.
            let mut gas = e.tx.as_ref().map(|tx| deal_gas::of_failed_tx(tx, "approve обмена", CostKind::ApproveGas)).unwrap_or_default();
            gas.extend(deal_gas::of_err_approve(&e));
            (gas, Some(e))
        }
    };
    // Хеша вошедшего разрешения площадка не называет: падение до этой записи потеряет его газ, второй раз он не спишется.
    charge(core, key, (&req.deal_id, &c.at), gas, None).await;
    if fail.as_ref().is_some_and(unnamed) {
        let what = format!("газ разрешения на {} на {}: площадка его не назвала", c.give, h::venue(&c.at.0));
        commit::commit(core, &key.deal, |d| deal_cash::uncounted(d, what)).await;
    }
    let Some(e) = fail else {
        local.approved = true;
        return None;
    };
    Some(again(core, key, c, &format!("разрешение на {} не прошло: {}", c.give, e.message), burnt(e.tx.as_deref())).await)
}

/// Разрешение вошло или могло войти, а сколько газа оно стоило, не известно: итог сделки неточный, молчать об этом нельзя. Ошибок нет.
fn unnamed(e: &GatewayError) -> bool {
    e.code == ErrorCode::OutcomeUnknown || e.tx.as_ref().is_some_and(|t| t.outcome != TxOutcome::NotIncluded && t.gas_bnb.is_none())
}

/// Отправка и разбор ответа. Возвращает: чего ждать; None — итог записан или исход надо искать. Ошибок нет.
async fn place(core: &Core, key: &Key, desk: &Desk, o: Order, sent: &Change, local: &mut Local) -> Option<Stop> {
    // Пока ID записывали в базу, кошелёк могла занять сделка.
    if let Some(why) = busy(core, sent, desk.acc.as_ref()) {
        let stop = waits(core, sent, desk.acc.as_ref(), why);
        if let Stop::Wait(step, ..) = &stop {
            send::set(core, key, sent, Swap::clone(step)).await;
        }
        send::idle(core, sent);
        return Some(stop);
    }
    local.approved = false;
    let id = o.req.deal_id.clone();
    match desk.x.trade(o.req).await {
        Ok(r) => done(core, key, sent, &r, local).await,
        Err(e) if unknown(&e) => {
            if dropped(&e) && whole(desk, sent).await {
                return Some(failed(core, key, sent, &e).await);
            }
            let text = format!("Сделка {}: исход обмена на {} неизвестен — {}", key.deal, sent.at.0, e.message);
            core.inner.deps.log(Level::Warn, LOG, Some(&sent.at.0), text, None).await;
            // Разрешения, вошедшие перед обменом: поиск их уже не назовёт. Без хеша обмена — иначе его чаевые сочлись бы списанными.
            charge(core, key, (&id, &sent.at), deal_gas::of_err_approve(&e), None).await;
            if let Some(p) = e.pending {
                save(core, key, sent, &p).await;
            }
            None
        }
        Err(e) => Some(failed(core, key, sent, &e).await),
    }
}

/// Не доказано ли, что обмена не будет: ушёл в сеть или есть чем его найти, а окончательного ответа нет. Ошибок нет.
fn unknown(e: &GatewayError) -> bool {
    e.code == ErrorCode::OutcomeUnknown || ((e.tx.is_some() || e.pending.is_some()) && !outcome_resolve::definitive(e))
}

/// Не вошла, отмены не было, и очередь кошелька уже свободна: закрытый бандл Ethereum мимо своих блоков (closed/track.rs), выброшенная транзакция Arbitrum
/// (send/track_l1.rs). Газа не стоила. Как у обычной продажи (op_error.rs not_included_free) — верим только вместе со сверкой остатка. Ошибок нет.
fn dropped(e: &GatewayError) -> bool {
    e.code == ErrorCode::TxNotIncluded && e.tx.as_ref().is_some_and(|t| t.outcome == TxOutcome::NotIncluded && t.cancel_hash.is_none())
}

/// Всё ли, что отдавал обмен, на кошельке. Не прочитали — нет. Ошибок нет.
async fn whole(desk: &Desk, sent: &Change) -> bool {
    let Swap::Sent { req, .. } = &sent.step else { return false };
    let row = desk.x.balance(&desk.token()).await;
    row.is_ok_and(|b| b.is_some_and(|b| b.free >= req.qty))
}

/// «Чем найти» — в запись. Ошибок нет.
async fn save(core: &Core, key: &Key, sent: &Change, p: &PendingRef) {
    edit(core, key, sent, |_, c| {
        if let Swap::Sent { pending, order_id, .. } = &mut c.step {
            **pending = p.clone();
            order_id.clone_from(&p.venue_ref);
        }
    })
    .await;
}

/// Обмен в блоке: итог — в сделку, траты вне его комиссий — в её затраты. Монеты не ушли — как откат. Возвращает: чего ждать; None — дальше сам. Ошибок нет.
async fn done(core: &Core, key: &Key, sent: &Change, r: &TradeResult, local: &mut Local) -> Option<Stop> {
    if r.filled_qty.is_zero() {
        let gas = r.chain.as_ref().map(|tx| deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas)).unwrap_or_default();
        return Some(free(core, key, sent, "обмен ничего не исполнил", gas, r.chain.as_ref()).await);
    }
    // Траты — до итога: упала программа между ними — итог найдут снова, а списанное второй раз не спишется.
    charge(core, key, (&r.request.deal_id, &sent.at), deal_gas::of_filled(r), r.chain.as_ref()).await;
    settle::apply(core, key, sent, r).await;
    local.approved = false;
    None
}

/// Обмена точно нет. Возвращает: чего ждать. Ошибок нет.
async fn failed(core: &Core, key: &Key, sent: &Change, e: &GatewayError) -> Stop {
    let mut gas = e.tx.as_ref().map(|tx| deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas)).unwrap_or_default();
    gas.extend(deal_gas::of_err_approve(e));
    let text = format!("Сделка {}: обмен на {} не прошёл — {}", key.deal, sent.at.0, e.message);
    core.inner.deps.log(Level::Warn, LOG, Some(&sent.at.0), text, None).await;
    free(core, key, sent, &e.message, gas, e.tx.as_deref()).await
}

/// Заплачен ли газ сорванной транзакции или её отмены. Ошибок нет.
fn burnt(tx: Option<&ChainTx>) -> bool {
    tx.is_some_and(|t| [t.gas_bnb, t.cancel_gas_bnb].into_iter().flatten().any(|x| !x.is_zero()))
}

/// Траты транзакции вне комиссий итога — в сделку, каждый хеш один раз: списанное записано в сделке по хешу (channel_costs) той же записью. Своего хеша у статьи нет
/// (разрешение внутри обмена) — берёт хеш `tx`. Принимает: ядро, часть, ID операции и площадку, статьи, транзакцию. Ошибок нет.
async fn charge(core: &Core, key: &Key, (id, at): (&str, &VenueId), mut gas: Vec<Wasted>, tx: Option<&ChainTx>) {
    for w in &mut gas {
        w.tx_hash = w.tx_hash.or_else(|| tx.map(|t| t.hash));
    }
    {
        let deals = lk(&core.inner.deals);
        let known = deals.get(&key.deal).and_then(|d| d.channel_costs.as_ref());
        let paid = |w: &Wasted| known.zip(w.tx_hash).is_some_and(|(k, h)| k.regular.contains_key(&h));
        gas.retain(|w| !paid(w));
    }
    deal_gas::charge_closed(core, id, at, &mut gas).await;
}

/// Шаг снова свободен: траты — в сделку, причина — в запись, деньги — ждущим обменам. Ошибок нет.
async fn free(core: &Core, key: &Key, sent: &Change, why: &str, gas: Vec<Wasted>, tx: Option<&ChainTx>) -> Stop {
    if let Swap::Sent { req, .. } = &sent.step {
        charge(core, key, (&req.deal_id, &sent.at), gas, tx).await;
    }
    let stop = again(core, key, sent, why, burnt(tx)).await;
    send::idle(core, sent);
    stop
}

/// Обмена не было: причина и счёт оплаченных срывов — в запись. Возвращает: повтор после паузы опроса; второй подряд за газ — бот сам больше не пробует. Ошибок нет.
async fn again(core: &Core, key: &Key, was: &Change, why: &str, paid: bool) -> Stop {
    let burnt = was.burnt + u32::from(paid);
    let step = match burnt {
        _ if !paid => Swap::Ready { why: Some(why.to_string()) },
        1 => Swap::Refused { why: why.to_string(), wait: WaitFor::Gas },
        _ => Swap::Refused { why: why.to_string(), wait: WaitFor::Person },
    };
    let done = edit(core, key, was, |_, c| (c.burnt, c.step) = (burnt, step.clone())).await;
    if paid && burnt > 1 && done.is_some() {
        call(core, key, was, why, "второй откат подряд, газ потрачен — сам бот больше не пробует, деньги на кошельке как есть").await;
    }
    Stop::Wait(Box::new(step), vec![Event::Pairs, Event::Secrets], poll(core, &was.at))
}

/// Ищет обмен `sent`, пока шаг не сменится. `past` — его отправил прежний процесс: спрашиваем сразу. Живому — после паузы: строка попыток пишется без ожидания базы и
/// могла ещё не лечь. Возвращает: true — обмен идёт дальше; false — искать нечем, решает человек. Ошибок нет.
pub(super) async fn follow(core: &Core, key: &Key, sent: &Change, past: bool, local: &mut Local) -> bool {
    let mut hunt = Hunt::new();
    let mut now = past;
    loop {
        if !std::mem::replace(&mut now, false) {
            rest(core, &sent.at).await;
        }
        let Some(c) = read(core, key).filter(|c| same(c, sent)) else { return true };
        let Swap::Sent { req, pending, .. } = &c.step else { return true };
        let x = match venue(core, key, &c.at).await {
            Ok(x) => x,
            Err(e) => {
                hunt.lost(core, key, &c, &e).await;
                continue;
            }
        };
        let row = if pending.key().is_empty() {
            match x.pending_for(&req.deal_id).await {
                Ok(Some((_, p))) => {
                    save(core, key, &c, &p).await;
                    p
                }
                Ok(None) => {
                    ask(core, key, &c, "кошелёк не помнит, отправлял ли он обмен", SEARCH).await;
                    continue;
                }
                Err(e) => {
                    hunt.lost(core, key, &c, &e).await;
                    continue;
                }
            }
        } else {
            (**pending).clone()
        };
        let stop = match x.resolve_trade((**req).clone(), &row).await {
            Ok(Some(r)) => done(core, key, &c, &r, local).await,
            Err(e) if outcome_resolve::definitive(&e) => Some(failed(core, key, &c, &e).await),
            Err(e) if e.code == ErrorCode::NotApplicable => {
                ask(core, key, &c, &e.message, "автоматически его не найти — проверьте транзакцию").await;
                return false;
            }
            other => {
                match other {
                    Err(e) => hunt.failed(core, key, &c, &e).await,
                    Ok(_) => hunt.missed += 1,
                }
                if hunt.over(core, &c.at) {
                    ask(core, key, &c, "сеть обмен не показывает", SEARCH).await;
                }
                continue;
            }
        };
        if let Some(stop) = stop {
            send::rest(core, key, &ticket(core, &c, None), stop).await;
        }
        return true;
    }
}

/// Кошелёк сделки. Ошибки: он не готов.
async fn venue(core: &Core, key: &Key, v: &VenueId) -> Result<Arc<dyn Venue>, GatewayError> {
    let x = dex_account::venue_deal(core, &key.deal, v).await;
    x.map_err(|why| GatewayError::new(ErrorCode::VenueNotConnected, Some(v.clone()), why))
}
