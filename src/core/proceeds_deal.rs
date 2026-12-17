//! Файл: core/proceeds_deal.rs
//! Что делает: решение 571 — задача обмена выручки одного кошелька (C1–C4 автомата design 5.3; исход — proceeds_settle.rs).
//! C1: режим кошелька — замок монеты базы coin_ride до подписи (занято — копится: цикл приоритетнее); сумма, котировка,
//! окупаемость — proceeds_quote.rs; пулы маршрута — в занятые (суд Р2). C2: ledger::open (пара dex_dex@сеть, шаг
//! Selling, план {"convert": …}), резерв худшего убытка в дневном лимите (суд Р1, как у цикла), ledger::save,
//! proceeds_pot::start (converting, резерв q) → отправка. C3–C4: Venue::dex_convert_trade под cycle_guard::scope_with (до
//! подачи — валюта та же, что в плане; замок монеты снимается в первом before_post — И2).
//! Кто вызывает: core/proceeds_convert.rs (run). Исход — core/proceeds_settle.rs.
//! От чего зависит: proceeds_{pot, convert, quote, settle}.rs, cycle_wallets.rs, coin_ride.rs, ledger.rs, day_reserve.rs.
//! Настройки: через proceeds_convert.rs (Cfg) и day_reserve.rs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{DexAccountId, Direction, Side, TradeRequest};
use crate::gateway::cycle_guard::SpendIn;
use crate::gateway::errors::{ErrorCode, GatewayError};

use super::coin_key::CoinKey;
use super::cycle_wallets::Claim;
use super::cycle_hooks::Spend;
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
pub async fn run(core: Core, pot: String, cfg: Cfg, mut claim: Claim, _run: Running) {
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
    // Суд Р2: пулы маршрута обмена — в занятые пулы площадки (снимает тот же защитник, что и занятость кошелька).
    let route: Vec<String> = quote.route.iter().flat_map(|r| &r.legs).flat_map(|l| &l.hops).map(|h| format!("{:?}", h.pool)).collect();
    if !super::cycle_wallets::add_pools(&mut claim, route) {
        super::proceeds_convert::mark(&core, &v);
        return tell(&core, &v, &pot, "копится: пул маршрута обмена в идущей сделке".into());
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
    // Суд Р1: резерв худшего убытка обмена в дневном лимите пары — как у цикла (X > 1 или режим займа).
    let spend = match reserve(&core, &p.wallet, &deal, gas, native) {
        Ok(f) => super::cycle_hooks::persisted(&core, &mut deal, f),
        Err(why) => {
            super::ledger::discard(&core, &deal.id);
            return tell(&core, &v, &pot, format!("копится: {why}"));
        }
    };
    super::ledger::save(&core, &deal).await;
    let rows = match super::proceeds_pot::start(&core, &pot, &deal.id, q) {
        Ok(r) => r,
        Err(why) => {
            super::ledger::discard(&core, &deal.id);
            super::persist::remove_nowait(&core.inner.deps.db, super::ledger::KIND, &deal.id);
            super::day_reserve::free(&core, &deal.id);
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
        spend,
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
    super::day_reserve::free(&core, &deal.id);
}

/// Что делает: суд Р1 — крючок резерва обмена: при X > 1 или у кошелька с заёмщиком (режим займа) — оценка (газ
/// котировки, валюта выручки = USD-монета сети) в дневном лимите пары и точная сумма перед каждой подачей
/// (day_reserve.rs); иначе — без резерва (один кошелёк в режиме кошелька — как цикл). Принимает: ядро, кошелёк, сделку,
/// газ, курс натива. Возвращает: крючок. Ошибки: лимит пары не задан, нет потолка отмены, не помещается.
fn reserve(core: &Core, wallet: &str, deal: &Deal, gas: Decimal, native: Decimal) -> Result<Spend, String> {
    let v = &deal.direction.buy_on;
    if !super::cycle_wallets::multi(core, v) && !super::cycle_wallets::borrower_ok(core, v, wallet) {
        return Ok(Box::new(|_: &SpendIn| Ok(())));
    }
    let pair = super::day_pair::of_direction(core, &deal.direction);
    super::day_reserve::required(core, &pair)?;
    let b = super::day_reserve::bounds(core, &v.0, native, Decimal::ZERO)?;
    super::day_reserve::take(core, &deal.id, &pair, gas)?;
    Ok(Box::new(super::day_reserve::spend_fn(core, &deal.id, b)))
}
