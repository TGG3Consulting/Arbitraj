//! Файл: core/proceeds_deal.rs
//! Что делает: решение 571 — задача обмена выручки одного кошелька (C1–C5 автомата design 5.3), вынесено из
//! proceeds_convert.rs (размер файла). Своя сделка учёта, свой журнал, свой исход; сделка цикла не трогается никогда.
//! C1 оценка: режим кошелька (у кошелька нет допущенного заёмщика) — замок монеты базы coin_ride (занято — копится до
//! следующего прохода: цикл приоритетнее); сумма, котировка и окупаемость — proceeds_quote.rs. C2: ledger::open (пара дня dex_dex@сеть, шаг Selling, план {"convert": …}) и ledger::save →
//! proceeds_pot::start (converting = id, резерв q) → отправка. C3–C4: Venue::dex_convert_trade под cycle_guard::scope_with
//! (до подачи: валюта та же, что в плане; замок монеты снимается в первом before_post — И2: q зафиксирован, резерв
//! сохранён). Резерва дневного лимита у обмена нет: его газ ограничен долей dex_dex.convert_gas_max_pct. Исходы (settle): исполнен — вложено = оценка
//! снятых строк, выручка = получено, газ и разрешения — затраты, Closed, строки сняты; отказ до отправки — discard,
//! копилка цела; откат / не попала / nonce занят отменой — газ в затраты, Closed «не исполнен», копилка цела, +1 неудача;
//! исход неизвестен — выяснение (решение 233), не выяснено — Halted, converting остаётся до человека.
//! Кто вызывает: core/proceeds_convert.rs (run). Исход — core/proceeds_settle.rs.
//! От чего зависит: proceeds_pot.rs, proceeds_convert.rs, cycle_wallets.rs, coin_ride.rs, ledger.rs, day_reserve.rs,
//! deal_gas.rs, gas_ticker.rs, outcome_resolve.rs, rules_apply.rs, gateway.
//! Настройки: через proceeds_convert.rs (Cfg), risk.outcome_poll_s / risk.outcome_max_s, day_reserve.rs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{DexAccountId, Direction, Side, TradeRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::coin_key::CoinKey;
use super::cycle_wallets::Claim;
use super::deal::Step;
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
    let est = p.total().1;
    let (q, out, gas, quote, cur) = match super::proceeds_quote::assess(&core, &p, &cfg, &x).await {
        Ok(r) => r,
        Err(why) => return tell(&core, &v, &pot, why),
    };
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
    super::proceeds_settle::settle(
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

