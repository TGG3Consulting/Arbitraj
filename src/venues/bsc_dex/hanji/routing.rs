//! Сравнивает доступные книги и AMM в общей валюте. Торговый билет принадлежит одному кошельку.
use super::{
    book::{Books, MarketBook},
    wire::Proof,
};
use crate::core::types::{Asset, Cost, CostKind, DexRoute, Quote, RouteMode, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::evm_profiles::BASE_MAINNET;
use crate::venues::bsc_dex::{exec, gas_ticker, hashflow, num, parts::Parts};
use alloy_primitives::{Address, B256, U256, keccak256};
use chrono::Utc;
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(super) struct Ticket {
    pub book: Arc<Books>,
    pub order: Proof,
    pub decs: (u8, u8),
    pub gas: Decimal,
}
type Map = HashMap<(Address, B256), Ticket>;
#[derive(Default, Clone)]
pub(super) struct Tickets(Arc<Mutex<Map>>);
impl Tickets {
    fn save(&self, t: Ticket) -> Option<B256> {
        let id = keccak256(t.order.data()?);
        let payer = t.order.payer;
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, q| q.book.expires > Utc::now().timestamp_millis());
        m.insert((payer, id), t);
        Some(id)
    }
    pub(super) fn take(&self, payer: Address, id: B256) -> Option<Ticket> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(payer, id))
    }
}
pub(in crate::venues::bsc_dex) fn active(p: &Parts) -> bool {
    p.ctx.chain_id() == Some(BASE_MAINNET)
        && p.ctx.flag("hanji.trading").unwrap_or(false)
        && p.hanji.current(p).is_some()
}
pub(super) fn eligible_baseline(q: &Quote, qty: Decimal, firm: bool, mixed: bool) -> bool {
    q.qty == qty
        && q.fillable_qty == qty
        && (!firm || q.route.as_ref().is_none_or(|r| r.executable))
        && (!mixed || crate::gateway::quote_stage::settlement_quote_supported(q, firm))
}
/// Что делает: индикативная котировка и билет по одной книге. Ошибки: Err(причина) — объём не в единицах токена, у
/// книги нет стороны или она не покрывает объём, средства кошелька не прочитаны, нет средств, разрешения или газа;
/// иначе «расчёт не сошёлся» (переполнение).
fn candidate(
    p: &Parts,
    book: &Arc<Books>,
    m: &MarketBook,
    asset: &Asset,
    side: Side,
    qty: Decimal,
) -> Result<(Quote, Ticket), String> {
    let mut why = String::new();
    candidate_in(p, book, m, asset, side, qty, &mut why).ok_or_else(|| {
        let why = if why.is_empty() {
            "расчёт уровней не сошёлся"
        } else {
            why.as_str()
        };
        format!("книга {:#x}: {why}", m.market)
    })
}

fn candidate_in(
    p: &Parts,
    book: &Arc<Books>,
    m: &MarketBook,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    why: &mut String,
) -> Option<(Quote, Ticket)> {
    let raw = num::to_units(qty, m.decimals.0)?;
    if raw.is_zero() || num::to_decimal(raw, m.decimals.0)? != qty {
        *why = "объём не в единицах токена".into();
        return None;
    }
    let buy = side == Side::Buy;
    let coin = asset.contract?;
    let (input, output) = if buy {
        (book.config.cash, coin)
    } else {
        (coin, book.config.cash)
    };
    let Some((direction, levels)) = m.direction(input) else {
        *why = "у книги нет этой стороны".into();
        return None;
    };
    let Some(f) = m.units.exact_quantity(levels, direction, raw, buy) else {
        *why = "уровни книги не покрывают объём".into();
        return None;
    };
    let price = super::quantity::limit_price(
        f.last_price,
        book.config.slip,
        direction == super::Side::BuyX,
    )?;
    let amount = if buy { f.spent } else { f.received };
    let cash = num::to_decimal(amount, m.decimals.1)?;
    let mut budget = f.spent;
    let mut minimum = f.received;
    let mut commission = (f.fee_y / m.units.y).try_into().ok()?;
    if buy && output == m.x {
        // Market may temporarily pull the whole bid at the limit before refunding better fills.
        let value = (raw / m.units.x).checked_mul(U256::from(price))?;
        let fee = value
            .checked_mul(U256::from(m.units.fee_rate))?
            .div_ceil(U256::from(super::RATE_SCALE));
        budget = value.checked_add(fee)?.checked_mul(m.units.y)?;
        commission = fee.try_into().ok()?;
    } else if !buy && input == m.x {
        let lots = raw / m.units.x;
        let scale = U256::from(super::RATE_SCALE);
        let value = lots.checked_mul(U256::from(price))?;
        minimum = value
            .checked_sub(
                value
                    .checked_mul(U256::from(m.units.fee_rate))?
                    .div_ceil(scale),
            )?
            .checked_mul(m.units.y)?;
        let highest = super::quantity::limit_price(levels.first()?.price, book.config.slip, true)?;
        commission = lots
            .checked_mul(U256::from(highest))?
            .checked_mul(U256::from(m.units.fee_rate))?
            .div_ceil(scale)
            .try_into()
            .ok()?;
    }
    let Some(who) = p.hanji.funds.get(
        p,
        BASE_MAINNET,
        input,
        book.config.executor,
        book.config.age,
    ) else {
        *why = "средства и разрешение кошелька не прочитаны".into();
        return None;
    };
    let planned_credit =
        crate::gateway::quote_stage::settlement() && !crate::gateway::quote_stage::is_final();
    let spend = if planned_credit {
        who.allowance
    } else {
        who.spend
    };
    if spend < budget {
        *why = "у кошелька не хватает средств или разрешения на бюджет книги".into();
        return None;
    }
    if who.native < num::to_units(book.config.gas, 18)? {
        *why = "у кошелька не хватает монеты газа на hanji.gas_budget_native".into();
        return None;
    }
    let mut seed = Vec::from(book.head.hash.as_slice());
    seed.extend_from_slice(who.who.as_slice());
    seed.extend_from_slice(m.market.as_slice());
    seed.extend_from_slice(input.as_slice());
    seed.extend_from_slice(&raw.to_be_bytes::<32>());
    let order = Proof {
        executor: book.config.executor,
        payer: who.who,
        market: m.market,
        input,
        output,
        budget,
        max_unspent: if buy {
            budget.checked_sub(U256::from(1))?
        } else {
            U256::ZERO
        },
        min_received: minimum,
        max_received: if buy { raw } else { U256::MAX },
        price,
        max_commission: commission,
        deadline: book
            .head
            .timestamp
            .to::<u64>()
            .checked_add(book.config.deadline)?,
        leg: keccak256(seed),
    };
    let q = Quote {
        venue: p.ctx.venue(),
        asset: asset.clone(),
        side,
        qty,
        fillable_qty: qty,
        avg_price: cash.checked_div(qty)?,
        costs: vec![Cost::new(
            CostKind::Gas,
            book.config.gas,
            gas_ticker::read(&p.ctx).ok()?,
            false,
        )],
        route: Some(DexRoute {
            mode: RouteMode::OrderbookIndicative,
            legs: vec![],
            block: book.head.number.to(),
            gas_units: 0,
            executable: false,
            exec_note: Some("Требуется проверка Hanji от кошелька".into()),
        }),
        at: Utc::now(),
        signal_route: None,
        pick: Some(format!("Hanji {:#x}", m.market)),
    };
    Some((
        q,
        Ticket {
            book: book.clone(),
            order,
            decs: m.decimals,
            gas: book.config.gas,
        },
    ))
}
/// Что делает: причина, по которой Hanji не выбран, — в заметку котировки (аудит 28.11.2026, п. 6: без тихого отката к
/// исходной котировке). Ok — дописывается к Quote.pick; Err — к тексту ошибки. Принимает: исходный результат, причину.
/// Возвращает: тот же результат с причиной. Ошибок нет.
fn noted(baseline: GatewayResult<Quote>, why: &str) -> GatewayResult<Quote> {
    match baseline {
        Ok(mut q) => {
            q.pick = Some(match q.pick.take() {
                Some(old) => format!("{old}; Hanji не выбран: {why}"),
                None => format!("Hanji не выбран: {why}"),
            });
            Ok(q)
        }
        Err(mut e) => {
            e.message.push_str(&format!("; Hanji: {why}"));
            Err(e)
        }
    }
}
/// Что делает: сравнивает исходную котировку с книгами Hanji и выбирает лучшую с газом. Источник выключен (не Base,
/// hanji.trading не «да»), монеты нет в книгах, исходная ошибка не NoRoute, нативная монета — исходная как есть;
/// иначе любой отказ Hanji — с причиной в заметке (noted). Ошибок своих нет.
pub(in crate::venues::bsc_dex) async fn consider(
    p: &Parts,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    baseline: GatewayResult<Quote>,
) -> GatewayResult<Quote> {
    if p.ctx.chain_id() != Some(BASE_MAINNET)
        || !p.ctx.flag("hanji.trading").unwrap_or(false)
        || baseline
            .as_ref()
            .is_err_and(|e| e.code != ErrorCode::NoRoute)
        || qty <= Decimal::ZERO
        || exec::native::is_native(&p.ctx, asset)
    {
        return baseline;
    }
    let Some(b) = p.hanji.current(p) else {
        return noted(
            baseline,
            "нет свежей книги (уведомление dex.hanji_book_failed — причина)",
        );
    };
    let Some(markets) = asset.contract.and_then(|a| b.by_coin.get(&a)) else {
        return baseline;
    };
    if let Err(e) = p.lag.check(&p.ctx) {
        return noted(baseline, &format!("узел отстаёт: {}", e.message));
    }
    if let Err(e) = crate::venues::bsc_dex::quote::direct::taxes(&p.quoting(), asset) {
        return noted(baseline, &format!("налоги монеты: {}", e.message));
    }
    let final_stage = crate::gateway::quote_stage::is_final();
    let mixed = crate::gateway::quote_stage::settlement();
    let mut score = None;
    let mut best = None;
    if let Ok(q) = &baseline
        && eligible_baseline(q, qty, final_stage, mixed)
    {
        score = hashflow::routing::total(p, q).await;
        if score.is_none() && !mixed {
            return noted(
                baseline,
                "полная стоимость исходной котировки не посчитана — сравнения нет",
            );
        }
    }
    let mut why = Vec::new();
    let mut options = Vec::new();
    for m in markets {
        match candidate(p, &b, m, asset, side, qty) {
            Ok(o) => options.push(o),
            Err(e) => why.push(e),
        }
    }
    let tasks = options.into_iter().map(|(q, t)| async move {
        if final_stage {
            super::routing_firm::firm(p, q, t).await
        } else {
            Ok((q, t))
        }
    });
    let Ok(all) =
        tokio::time::timeout(b.config.timeout, futures_util::future::join_all(tasks)).await
    else {
        let ms = b.config.timeout.as_millis();
        return noted(
            baseline,
            &format!("проверка не уложилась в hanji.quote_budget_ms ({ms} мс)"),
        );
    };
    for r in all {
        let (q, t) = match r {
            Ok(v) => v,
            Err(e) => {
                why.push(e);
                continue;
            }
        };
        let Some(net) = hashflow::routing::total(p, &q).await else {
            why.push("полная стоимость котировки Hanji не посчитана".into());
            continue;
        };
        if score.is_none_or(|old| {
            if side == Side::Buy {
                net < old
            } else {
                net > old
            }
        }) {
            score = Some(net);
            best = Some((q, t));
        } else {
            why.push(format!("с газом хуже исходной ({})", net.normalize()));
        }
    }
    let Some((mut q, t)) = best else {
        let text = if why.is_empty() {
            "ни одна книга не дала котировку".to_string()
        } else {
            why.join("; ")
        };
        return noted(baseline, &text);
    };
    if !p.hanji.current(p).is_some_and(|x| Arc::ptr_eq(&x, &b)) {
        return noted(baseline, "книга сменилась во время проверки");
    }
    if final_stage {
        let Some(id) = p.hanji.tickets.save(t) else {
            return noted(baseline, "билет не сохранён (calldata не собрана)");
        };
        if let Some(r) = q.route.as_mut() {
            r.mode = RouteMode::Orderbook(id);
        }
    }
    Ok(q)
}
pub(in crate::venues::bsc_dex) fn breaks(
    p: &Parts,
    asset: &Asset,
    side: Side,
    max: Decimal,
) -> Vec<Decimal> {
    let Some(b) = p.hanji.current(p) else {
        return vec![];
    };
    let mut result = Vec::new();
    if let Some(markets) = asset.contract.and_then(|a| b.by_coin.get(&a)) {
        for m in markets {
            let buy = side == Side::Buy;
            let coin = asset.contract.expect("проверено выше");
            let Some((dir, levels)) = m.direction(if buy { b.config.cash } else { coin }) else {
                continue;
            };
            let Some(raw) = num::to_units(max, m.decimals.0) else {
                continue;
            };
            if let Some(points) = m.units.quantity_points(levels, dir, raw, coin == m.x) {
                result.extend(
                    points
                        .into_iter()
                        .filter_map(|q| num::to_decimal(q, m.decimals.0)),
                );
            }
        }
    }
    result.sort_unstable();
    result.dedup();
    result
}
