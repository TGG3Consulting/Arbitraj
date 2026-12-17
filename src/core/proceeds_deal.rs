//! Файл: core/proceeds_deal.rs
//! Что делает: решение 571 — задача обмена выручки одного кошелька (C1–C5 автомата design 5.3), вынесено из
//! proceeds_convert.rs (размер файла). Своя сделка учёта, свой журнал, свой исход; сделка цикла не трогается никогда.
//! C1 оценка: режим кошелька (у кошелька нет допущенного заёмщика) — замок монеты базы coin_ride (занято — копится до
//! следующего прохода: цикл приоритетнее); q = min(копилка, баланс базы); котировка Venue::dex_convert_quote по графу
//! вселенной в валюту настройки; out − газ ≤ 0 или газ > out × dex_dex.convert_gas_max_pct / 100 — копится («окупится от
//! ≈ газ × 100 / доля»). C2: ledger::open (пара дня dex_dex@сеть, шаг Selling, план {"convert": …}) и ledger::save →
//! proceeds_pot::start (converting = id, резерв q) → отправка. C3–C4: Venue::dex_convert_trade под cycle_guard::scope_with
//! (до подачи: валюта та же, что в плане; замок монеты снимается в первом before_post — И2: q зафиксирован, резерв
//! сохранён; резерв худшего убытка дневного лимита — day_reserve.rs). Исходы (settle): исполнен — вложено = оценка
//! снятых строк, выручка = получено, газ и разрешения — затраты, Closed, строки сняты; отказ до отправки — discard,
//! копилка цела; откат / не попала / nonce занят отменой — газ в затраты, Closed «не исполнен», копилка цела, +1 неудача;
//! исход неизвестен — выяснение (решение 233), не выяснено — Halted, converting остаётся до человека.
//! Кто вызывает: core/proceeds_convert.rs (run), core/restart_convert.rs (settle).
//! От чего зависит: proceeds_pot.rs, proceeds_convert.rs, cycle_wallets.rs, coin_ride.rs, ledger.rs, day_reserve.rs,
//! deal_gas.rs, gas_ticker.rs, outcome_resolve.rs, rules_apply.rs, gateway.
//! Настройки: через proceeds_convert.rs (Cfg), risk.outcome_poll_s / risk.outcome_max_s, day_reserve.rs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{
    Asset, CostKind, DexAccountId, Direction, Side, TradeRequest, TradeResult,
};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::coin_key::CoinKey;
use super::cycle_wallets::Claim;
use super::deal::{Deal, Step};
use super::engine::Core;
use super::proceeds_convert::{Cfg, Running, tell};

/// Название операции в журнале.
pub const OP: &str = "Обмен выручки DEX ↔ DEX";

/// Замок монеты базы до подписи (И2): снимается один раз — в первом before_post или при выходе.
struct CoinLock {
    core: Core,
    key: CoinKey,
    held: AtomicBool,
}

impl CoinLock {
    fn release(&self) {
        if self.held.swap(false, Ordering::SeqCst) {
            super::coin_ride::free_active(&self.core, &self.key);
        }
    }
}

impl Drop for CoinLock {
    fn drop(&mut self) {
        self.release();
    }
}

/// Что делает: задача обмена одной копилки (см. шапку). Принимает: ядро, id копилки, настройки, занятость кошелька,
/// признак «обмен идёт». Ошибок нет: причины — в журнал core.proceeds.
pub async fn run(core: Core, pot: String, cfg: Cfg, _claim: Claim, _run: Running) {
    let Some(p) = super::proceeds_pot::get(&core, &pot) else {
        return;
    };
    let (v, acc) = (p.venue.clone(), DexAccountId(p.wallet.clone()));
    if p.base.contract == Some(cfg.token) {
        return tell(
            &core,
            &v,
            &pot,
            "база = валюта выручки — менять нечего".into(),
        );
    }
    let lock = if super::cycle_wallets::borrower_ok(&core, &v, &p.wallet) {
        None
    } else {
        let key = CoinKey::of(&p.base);
        if !super::coin_ride::take(&core, &key) {
            super::proceeds_convert::mark(&core, &v);
            return tell(&core, &v, &pot, "копится: монета базы в сделке".into());
        }
        Some(Arc::new(CoinLock {
            core: core.clone(),
            key,
            held: AtomicBool::new(true),
        }))
    };
    let x = match core.inner.deps.gw.get_as(&v, Some(&acc)).await {
        Ok(x) => x,
        Err(e) => {
            return tell(
                &core,
                &v,
                &pot,
                format!("копится: площадка не готова — {}", e.message),
            );
        }
    };
    let (total, est) = p.total();
    let have = match x.balance(&p.base.ticker).await {
        Ok(Some(b)) => b.free,
        Ok(None) => {
            return tell(
                &core,
                &v,
                &pot,
                format!("копится: нет строки {} в балансах кошелька", p.base.ticker),
            );
        }
        Err(e) => {
            return tell(
                &core,
                &v,
                &pot,
                format!("копится: баланс не прочитан — {}", e.message),
            );
        }
    };
    let q = total.min(have);
    if q <= Decimal::ZERO {
        return tell(
            &core,
            &v,
            &pot,
            format!("копится: на кошельке нет {}", p.base.ticker),
        );
    }
    let cur = Asset {
        chain: p.base.chain.clone(),
        ticker: cfg.ticker.clone(),
        contract: Some(cfg.token),
    };
    let quote = match x.dex_convert_quote(&cur, &p.base, q).await {
        Ok(qt) => qt,
        Err(e) => {
            return tell(
                &core,
                &v,
                &pot,
                format!("копится: котировка обмена — {}", e.message),
            );
        }
    };
    let out = quote.fillable_qty.min(q) * quote.avg_price;
    let costs: Vec<_> = quote.costs.iter().filter(|c| !c.in_price).collect();
    if costs.iter().any(|c| c.asset != cfg.ticker) {
        return tell(
            &core,
            &v,
            &pot,
            "копится: затраты котировки обмена не в валюте выручки".into(),
        );
    }
    let gas: Decimal = costs.iter().map(|c| c.amount).sum();
    if out - gas <= Decimal::ZERO || gas * Decimal::ONE_HUNDRED > out * cfg.gas_max_pct {
        let from = gas * Decimal::ONE_HUNDRED / cfg.gas_max_pct;
        let t = format!(
            "копится: {q} {} ≈ {} {}, газ обмена ≈ {} — окупится от ≈ {} (dex_dex.convert_gas_max_pct)",
            p.base.ticker,
            out.round_dp(4),
            cfg.ticker,
            gas.round_dp(4),
            from.round_dp(2)
        );
        return tell(&core, &v, &pot, t);
    }
    if q < total {
        tell(
            &core,
            &v,
            &pot,
            format!(
                "на кошельке меньше копилки на {} {} — меняется сколько есть",
                total - q,
                p.base.ticker
            ),
        );
    }
    let native = p.rows.last().map(|r| r.native).unwrap_or_default();
    let ids: Vec<String> = p.rows.iter().map(|r| r.cycle.clone()).collect();
    let plan = json!({"convert": {"pot": pot, "cycles": ids, "q": q, "currency": cfg.ticker, "token": cfg.token,
        "out": out, "gas": gas, "route": quote.route, "native": native, "estimate": est}});
    let dir = Direction {
        asset: p.base.clone(),
        buy_on: v.clone(),
        sell_on: v.clone(),
    };
    let mut deal = super::ledger::open(&core, &dir, plan, Decimal::ZERO, Some(acc.clone()));
    deal.step = Step::Selling;
    deal.note(format!(
        "Обмен выручки: {q} {} → ≈ {} {} (газ ≈ {gas})",
        p.base.ticker,
        out.round_dp(4),
        cfg.ticker
    ));
    super::ledger::save(&core, &deal).await;
    let rows = match super::proceeds_pot::start(&core, &pot, &deal.id, q) {
        Ok(r) => r,
        Err(why) => {
            super::ledger::discard(&core, &deal.id);
            return tell(&core, &v, &pot, why);
        }
    };
    let worst = quote.avg_price * (Decimal::ONE - cfg.slip_pct / Decimal::ONE_HUNDRED);
    let req = TradeRequest {
        venue: v.clone(),
        asset: p.base.clone(),
        side: Side::Sell,
        qty: q,
        worst_price: worst,
        deal_id: deal.id.clone(),
        route: quote.route.clone(),
        exit_position: false,
        remeasure: None,
    };
    let (c2, v2, token) = (core.clone(), v.clone(), cfg.token);
    let check = move || {
        if let Some(l) = &lock {
            l.release();
        }
        match super::proceeds_convert::cfg(&c2, &v2) {
            Ok(c) if c.token == token => Ok(()),
            _ => Err(GatewayError::new(
                ErrorCode::NotConfigured,
                Some(v2.clone()),
                "валюта выручки сменилась — отказ до отправки",
            )),
        }
    };
    let res = crate::gateway::cycle_guard::scope_with(
        check,
        || {},
        no_spend,
        x.dex_convert_trade(&cur, req.clone()),
    )
    .await;
    let spent: Vec<String> = rows.iter().map(|r| r.cycle.clone()).collect();
    settle(
        &core,
        &mut deal,
        (&pot, &spent),
        native,
        res,
        Some((&x, &cur, &req)),
    )
    .await;
}

/// Крючок резерва обмена: без резерва — газ обмена ограничен долей dex_dex.convert_gas_max_pct (обмен меняет уже
/// засчитанную выручку). Ошибок нет.
fn no_spend(_: &crate::gateway::cycle_guard::SpendIn) -> GatewayResult<()> {
    Ok(())
}

/// Ссылки для выяснения неизвестного исхода: адаптер, валюта, запрос.
pub type Ask<'a> = (
    &'a Arc<dyn crate::gateway::contract::Venue>,
    &'a Asset,
    &'a TradeRequest,
);

/// Что делает: исход сделки обмена (C5a/C5b/C5c, см. шапку). Принимает: ядро, сделку, (копилка, строки плана), курс натива,
/// итог, ссылки для выяснения (None — не выяснять). Ошибок нет.
pub async fn settle(
    core: &Core,
    deal: &mut Deal,
    (pot, spent): (&str, &[String]),
    native: Decimal,
    res: GatewayResult<TradeResult>,
    ask: Option<Ask<'_>>,
) {
    let v = deal.direction.buy_on.clone();
    let wallet = deal.dex_account.clone().map(|a| a.0).unwrap_or_default();
    let found = match res {
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let who = super::rules_apply::Who {
                acc: deal.dex_account.as_ref(),
                exit: false,
                polled: true,
            };
            let _ = super::rules_apply::on_error_as(core, OP, &v, who, Some(&deal.id), &e, 1).await;
            let got = match (ask, e.pending.as_deref()) {
                (Some((x, cur, req)), Some(p)) => {
                    let p = p.clone();
                    super::outcome_resolve::poll(core, OP, &deal.id, &v, &e, || {
                        x.dex_convert_resolve(cur, req.clone(), &p)
                    })
                    .await
                }
                _ => None,
            };
            if got.is_some() {
                super::outcome_resolve::done(
                    core,
                    OP,
                    &deal.id,
                    &v,
                    &e,
                    "обмен выручки выяснен ботом",
                )
                .await;
            }
            match got {
                Some(r) => r,
                None => {
                    let why = format!(
                        "обмен выручки: исход неизвестен — ручная проверка ({})",
                        e.message
                    );
                    return super::ledger::finish(core, deal, Step::Halted, &why).await;
                }
            }
        }
        other => other,
    };
    match found {
        Ok(r) if r.filled_qty > Decimal::ZERO => {
            let est: Decimal = super::proceeds_pot::get(core, pot)
                .map(|p| {
                    p.rows
                        .iter()
                        .filter(|r| spent.contains(&r.cycle))
                        .map(|r| r.usd)
                        .sum()
                })
                .unwrap_or_default();
            deal.invested = est;
            deal.proceeds = r.filled_qty * r.avg_price;
            gas_of(core, deal, &r, native);
            deal.note(format!(
                "Обмен выручки исполнен: {} {} → {} ({})",
                r.filled_qty, deal.direction.asset.ticker, deal.proceeds, r.venue_ref
            ));
            deal.sells.push(r);
            super::ledger::finish(core, deal, Step::Closed, "обмен выручки исполнен").await;
            super::proceeds_pot::done(core, pot, &deal.id, spent);
            super::proceeds_convert::ok(core, &v, &wallet);
        }
        Err(e) if e.tx.is_none() && e.code != ErrorCode::OutcomeUnknown => {
            super::ledger::discard(core, &deal.id);
            super::persist::remove_nowait(&core.inner.deps.db, super::ledger::KIND, &deal.id);
            super::proceeds_pot::done(core, pot, &deal.id, &[]);
            tell(
                core,
                &v,
                pot,
                format!("копится: обмен не отправлен — {}", e.message),
            );
        }
        other => {
            let why = match &other {
                Ok(_) => "обмен выручки не исполнен".to_string(),
                Err(e) => format!("обмен выручки не исполнен: {}", e.message),
            };
            if let Err(e) = &other
                && let Some(tx) = &e.tx
            {
                let gas = tx.gas_bnb.unwrap_or_default() + tx.cancel_gas_bnb.unwrap_or_default();
                super::deal_book::spend(deal, CostKind::Gas, gas * native);
            }
            super::ledger::finish(core, deal, Step::Closed, &why).await;
            super::proceeds_pot::done(core, pot, &deal.id, &[]);
            super::proceeds_convert::failed(core, &v, &wallet).await;
        }
    }
}

/// Газ и разрешения исполненного обмена — затраты курсом натива из копилки. Ошибок нет.
fn gas_of(core: &Core, deal: &mut Deal, r: &TradeResult, native: Decimal) {
    if let Ok(g) = super::gas_ticker::at(&core.inner.deps.settings, &deal.direction.buy_on) {
        super::deal_book::spend(deal, CostKind::Gas, r.fee_in(&g) * native);
    }
    for w in super::deal_gas::of_filled(r) {
        super::deal_book::spend(deal, w.kind, w.bnb * native);
    }
}
