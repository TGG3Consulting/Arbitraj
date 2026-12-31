//! Файл: core/deal_gas.rs
//! Что делает: решение 236, дополнение (техлид 09.11 по поручению Тиграна: «итог каждой сделки точный и честный, со
//! ВСЕМИ затратами») — газ, который раньше не попадал в итог сделки, идёт в её затраты (spent) один раз:
//! - газ разрешений (approve) перед обменом DEX (ChainTx::approve_gas_bnb у успеха, GatewayError::approve_gas_bnb у
//!   ошибки — ставит адаптер, venues/bsc_dex/exec/swap_send.rs, venues/kyberswap/trade.rs);
//! - чаевые канала отправки (ChainTx::tip_bnb — адаптер ставит их, только когда обмен в блоке или откатился в блоке)
//!   и газ отдельной транзакции их перевода (ChainTx::tip_gas_bnb — по её квитанции; решение 236, дополнение п. 6);
//! - газ откатившегося / отменённого / неисполненного обмена (газ транзакции, газ отмены, занявшей nonce) — раньше
//!   только статистика газа монеты (gas_stats.rs);
//! - газ неудачного вывода из кошелька DEX (откат перевода, отмена, занявшая nonce) — раньше нигде (transfers.rs).
//!
//! BNB → USDT — живой ценой BNB, как остальной газ (fills::usdt_in → convert.rs); нет цены — в итог не входит, строка в
//! хронологию и журнал, сделка помечена «итог неточный» (Deal.uncounted, как fills.rs). Строка хронологии — что и сколько.
//! Открытая сделка (у вызывающего своя копия) — charge; закрытая (возврат USDT после закрытия) — charge_closed: итог
//! сделки, итог дня (daily::settle с −затратой), итог монеты (gas_stats), журнал — как deal_return_cost::after.
//! Кто вызывает: trade_ops.rs (собирает), transfers.rs (собирает), executor.rs, sell.rs, relay.rs, manual_relay.rs
//! (charge), cash_relay_retry.rs (charge_closed; сделка по ID перегона — relay_owner.rs), cycle_deal.rs (лист approve и
//! чаевых цикла).
//! От чего зависит: deal.rs, fills.rs (usdt_in), convert.rs (GAS_TICKER), ledger.rs, daily.rs, daily_commit.rs,
//! gas_stats.rs, core/types (ChainTx, TradeResult, Cost), deal_book.rs (статьи затрат и начисления дня, решение 257).
//! Настройки: venue.quote_asset (подпись расчётной монеты; пересчёт — через fills::usdt_in), dex.gas_ticker (подпись газа).

use rust_decimal::Decimal;

use crate::core::types::{ChainId, ChainTx, Cost, CostKind, TradeResult, TxOutcome, Unit, VenueId};
use crate::gateway::errors::GatewayError;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, lk};

/// Одна статья газа вне итога обмена / вывода: что это и сколько BNB.
#[derive(Debug, Clone, PartialEq)]
pub struct Wasted {
    /// Для хронологии: «approve», «чаевые канала», «откат обмена», «отмена обмена» и т. п.
    pub tx_hash: Option<alloy_primitives::B256>,
    pub what: String,
    /// Вид затраты (Gas, ApproveGas, ChannelTip, TransferGas) — все платятся из резерва BNB (convert::is_gas).
    pub kind: CostKind,
    pub bnb: Decimal,
}

/// Что делает: статья, если сумма есть и не ноль. Принимает: что, вид, сумму. Возвращает: 0 или 1 статью. Ошибок нет.
fn item(what: &str, kind: CostKind, bnb: Option<Decimal>) -> Option<Wasted> {
    bnb.filter(|b| !b.is_zero()).map(|bnb| Wasted {
        tx_hash: None,
        what: what.to_string(),
        kind,
        bnb,
    })
}

/// Что делает: газ сверх газа самого обмена у ИСПОЛНЕННОГО обмена (газ обмена уже в TradeResult.fees → fills.rs):
/// approve, чаевые канала и газ транзакции их перевода. Принимает: итог. Возвращает: статьи. Ошибок нет.
pub fn of_filled(r: &TradeResult) -> Vec<Wasted> {
    let Some(c) = &r.chain else {
        return vec![];
    };
    let mut list: Vec<_> = [
        item("approve", CostKind::ApproveGas, c.approve_gas_bnb),
        item("чаевые канала", CostKind::ChannelTip, c.tip_bnb),
        item(TIP_GAS, CostKind::ChannelTip, c.tip_gas_bnb),
    ]
    .into_iter()
    .flatten()
    .collect();
    for w in &mut list {
        if w.kind == CostKind::ChannelTip {
            w.tx_hash = Some(c.tip_hash.unwrap_or(c.hash));
        }
    }
    list
}

/// Статья «газ перевода чаевых» (решение 236, дополнение п. 6): чаевые идут отдельной транзакцией (nonce + 1 в том же
/// бандле), её газ в квитанции обмена не входит.
const TIP_GAS: &str = "газ перевода чаевых";

/// Что делает: весь газ транзакции, которая не дала исполнения (откат, отмена, занявшая nonce, обмен в блоке без
/// монет): газ самой транзакции, газ отмены, чаевые и газ их перевода, approve перед ней. Принимает: факт транзакции, что за операция
/// («обмена» / «перевода»), вид газа транзакции (Gas / TransferGas). Возвращает: статьи. Ошибок нет.
pub fn of_failed_tx(tx: &ChainTx, op: &str, kind: CostKind) -> Vec<Wasted> {
    let own = match tx.outcome {
        TxOutcome::Reverted => format!("откат {op}"),
        _ => format!("{op} без исполнения"),
    };
    let mut list: Vec<_> = [
        item(&own, kind, tx.gas_bnb),
        item(&format!("отмена {op}"), kind, tx.cancel_gas_bnb),
        item("чаевые канала", CostKind::ChannelTip, tx.tip_bnb),
        item(TIP_GAS, CostKind::ChannelTip, tx.tip_gas_bnb),
        item("approve", CostKind::ApproveGas, tx.approve_gas_bnb),
    ]
    .into_iter()
    .flatten()
    .collect();
    for w in &mut list {
        w.tx_hash = if w.what == own {
            Some(tx.hash)
        } else if w.what.starts_with("отмена ") {
            tx.cancel_hash
        } else if w.kind == CostKind::ChannelTip {
            Some(tx.tip_hash.unwrap_or(tx.hash))
        } else {
            None
        };
    }
    list
}

/// Что делает: газ разрешений, отправленных до ошибки обмена (GatewayError::approve_gas_bnb). Ошибок нет.
pub fn of_err_approve(e: &GatewayError) -> Vec<Wasted> {
    item("approve", CostKind::ApproveGas, e.approve_gas())
        .into_iter()
        .collect()
}

/// Что делает: сумма статей в USDT живой ценой BNB (fills::usdt_in; монета сделки не участвует — у сделки с BNB газ тоже по
/// живой цене BNB). Принимает: ядро, площадку (котируемая монета venue.quote_asset), статьи. Возвращает: (BNB, USDT).
/// Ошибки: текст — нет живой цены BNB или не задана venue.quote_asset. Аудит 28.11.2026: третьим — подписи
/// (Units: тикер газа и расчётная монета площадки) для текстов хронологии и журнала. Решение 770: `unit` — валюта сети сделки и её K; None — одна валюта.
async fn usd(
    core: &Core,
    venue: &VenueId,
    chain: Option<&ChainId>,
    list: &[Wasted],
    unit: Option<&Unit>,
) -> (Decimal, Result<Decimal, String>, Units) {
    let bnb: Decimal = list.iter().map(|w| w.bnb).sum();
    let quote = match unit {
        Some(u) => u.d().to_string(),
        None => crate::settings::venue_quotes::base(&core.inner.deps.settings, At { venue: Some(&venue.0), coin: None })
            .unwrap_or_else(|_| "расчётную монету (venue.quote_asset не задана)".to_string()),
    };
    // Решение 416: тикер газа — dex.gas_ticker площадки (core/gas_ticker.rs); не задана — пересчёта нет, причина.
    // Решение 430: у биржи — газ сети сделки (chain; None — сеть по умолчанию).
    let gas = match super::gas_ticker::for_venue_in(core, venue, chain) {
        Ok(g) => g,
        Err(e) => {
            let u = Units {
                gas: "монеты газа".to_string(),
                quote,
            };
            return (bnb, Err(e), u);
        }
    };
    let c = Cost::new(CostKind::Gas, bnb, &gas, false);
    let r = super::fills::usdt_in(core, venue, "", Decimal::ONE, &c, unit).await;
    (bnb, r, Units { gas, quote })
}

/// Подписи монет в текстах (аудит 28.11.2026): тикер газа площадки (dex.gas_ticker: BNB у BSC, ETH у Base/Ethereum)
/// и расчётная монета (venue.quote_asset площадки). У BSC тексты прежние — BNB и USDT.
struct Units {
    gas: String,
    quote: String,
}

/// Что делает: строка хронологии «Газ вне обмена в затратах сделки: approve 0.0001 BNB, … = 0.06 USDT» (монеты —
/// Units площадки). Ошибок нет.
fn line(list: &[Wasted], bnb: Decimal, usd: &Result<Decimal, String>, n: &Units) -> String {
    let (g, q) = (&n.gas, &n.quote);
    let parts: Vec<String> = list
        .iter()
        .map(|w| format!("{} {} {g}", w.what, w.bnb))
        .collect();
    let tail = match usd {
        Ok(u) => format!("= {} {q} — в затратах сделки", u.round_dp(6)),
        Err(_) => {
            format!("= {bnb} {g} — не пересчитан в {q} (нет живой цены {g}), итог сделки без него")
        }
    };
    format!("Газ вне итога обмена: {} {tail}", parts.join(", "))
}

/// Что делает: вносит статьи в затраты открытой сделки (spent) и строку в хронологию; нет цены BNB — журнал
/// core.ledger. Статьи забираются (один раз). Принимает: ядро, сделку (копию вызывающего), площадку, статьи. Ошибок нет.
pub async fn charge(core: &Core, deal: &mut Deal, venue: &VenueId, list: &mut Vec<Wasted>) {
    let list = std::mem::take(list);
    if list.is_empty() {
        return;
    }
    let chain = deal.direction.asset.chain.clone();
    let unit = super::cash_rate::unit_of_deal(core, deal);
    let (bnb, u, n) = usd(core, venue, chain.as_ref(), &list, unit.as_ref()).await;
    deal.note(line(&list, bnb, &u, &n));
    match u {
        Ok(u) => {
            super::deal_book::spend_wasted(deal, &list, u);
            for w in &list {
                if let Some(h) = w.tx_hash {
                    super::channel_cost_recovery::charged(
                        deal,
                        h,
                        w.what != "чаевые канала",
                        w.bnb,
                    );
                    super::channel_cost_recovery::remember_rate(deal, h, u.checked_div(bnb));
                }
            }
        }
        Err(e) => {
            deal.uncounted.push(unpriced(bnb, &n));
            warn(core, venue, &deal.id, bnb, &e, &n).await;
        }
    }
}

/// Газ, не вошедший в итог, — пометка сделки «итог неточный», как у комиссии (fills.rs charge; критик правок П8.1, Н3). Ошибок нет.
fn unpriced(bnb: Decimal, n: &Units) -> String {
    format!("{} {}: нет живой цены", bnb.normalize(), n.gas)
}

/// Что делает: как charge, но у сделки в памяти ядра (закрытой — возврат USDT идёт после закрытия): затраты, итог
/// (result_usd − USDT), сохранение; итог дня (daily::settle с −USDT), итог монеты (gas_stats), журнал core.ledger.
/// Сделки нет (перегон вне сделки) — только журнал. Решение 394 (ревью 4 t179): сделка — по ID перегона
/// (relay_owner.rs: «<сделка>u», повторы, «Перегнать», куски общего возврата). Принимает: ядро, id перегона, площадку,
/// статьи. Ошибок нет.
pub async fn charge_closed(core: &Core, id: &str, venue: &VenueId, list: &mut Vec<Wasted>) {
    let list = std::mem::take(list);
    if list.is_empty() {
        return;
    }
    // Решение 430: сеть сделки перегона — для тикера газа у биржи (сделки нет — сеть по умолчанию).
    let chain = {
        let deals = lk(&core.inner.deals);
        super::relay_owner::owner(deals.keys(), id)
            .and_then(|k| deals.get(&k))
            .and_then(|d| d.direction.asset.chain.clone())
    };
    let unit = super::deal_cash::unit_of_relay(core, id);
    let (bnb, u, n) = usd(core, venue, chain.as_ref(), &list, unit.as_ref()).await;
    let text = line(&list, bnb, &u, &n);
    let found = {
        let mut deals = lk(&core.inner.deals);
        // Решение 394 (ревью 4 t179): ID перегона — ID сделки с суффиксом перегона (relay_owner.rs).
        let key = super::relay_owner::owner(deals.keys(), id);
        key.and_then(|k| deals.get_mut(&k)).map(|d| {
            d.note(text.clone());
            if let Ok(u) = &u {
                super::deal_book::spend_wasted(d, &list, *u);
                for w in &list {
                    if let Some(h) = w.tx_hash {
                        super::channel_cost_recovery::charged(
                            d,
                            h,
                            w.what != "чаевые канала",
                            w.bnb,
                        );
                        super::channel_cost_recovery::remember_rate(d, h, u.checked_div(bnb));
                    }
                }
                if let Some(r) = d.result_usd.as_mut() {
                    *r -= *u;
                }
            } else {
                d.uncounted.push(unpriced(bnb, &n));
            }
            d.clone()
        })
    };
    let Some(d) = found else {
        let t = format!("{id}: {text} (сделки нет — перегон вне сделки)");
        log(core, Level::Info, venue, t).await;
        return;
    };
    super::ledger::save_now(core, &d.id).await;
    match u {
        Ok(u) if d.result_usd.is_some() && !u.is_zero() => {
            let mut x = d.clone();
            let trip = super::deal_book::settle_closed(core, &mut x, -u).await;
            super::gas_stats::record_result(core, &d.direction.asset, -u).await;
            let (g, q) = (&n.gas, &n.quote);
            let t = format!(
                "Сделка {id}: газ {} {g} = {} {q} вычтен из итога, итог {} {q}",
                bnb,
                u.round_dp(6),
                d.result_usd.unwrap_or_default().round_dp(4)
            );
            log(core, Level::Info, venue, t).await;
            super::daily_commit::announce(core, &trip).await;
        }
        Ok(_) => {}
        Err(e) => warn(core, venue, id, bnb, &e, &n).await,
    }
}

/// Журнал «газ не пересчитан в USDT» (монеты — Units площадки). Ошибок нет.
async fn warn(core: &Core, venue: &VenueId, id: &str, bnb: Decimal, e: &str, n: &Units) {
    let (g, q) = (&n.gas, &n.quote);
    let t = format!("{id}: газ {bnb} {g} не переведён в {q} ({e}) — итог сделки без него");
    log(core, Level::Warn, venue, t).await;
}

/// Запись в журнал core.ledger. Ошибок нет.
async fn log(core: &Core, level: Level, venue: &VenueId, text: String) {
    core.inner
        .deps
        .log(level, "core.ledger", Some(&venue.0), text, None)
        .await;
}
