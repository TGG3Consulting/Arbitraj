//! Файл: core/cycle_deal.rs
//! Что делает: сделка цикла DEX ↔ DEX (решение 124) — короткий исполнитель ядра вместо executor.rs: у цикла нет
//! перевода, депозита, зачисления, режима застрявшей монеты, частичной покупки и возврата USDT — деньги не покидают
//! кошелёк, цикл атомарен (весь в блоке или ничего). Шаги: замок «одна сделка на монету» по базовой монете (решение
//! 118) → третий замок сухого режима (как buy_gate) → сделка в учёте (ledger::open; направление: базовая, buy_on =
//! sell_on = площадка DEX) → ОДИН вызов Venue::dex_cycle_trade (повторов нет — стартовое правило Тиграна) →
//! - исполнено: учёт по факту (вложено = вход × курс базовой, выручка = выход × курс, затраты = газ × курс BNB — курсы
//!   адаптера по его пулам), ledger::finish Closed (план ↔ факт, итог дня, deal.closed);
//! - отказ ДО отправки (нет транзакции: цена ушла, проба откатилась, газ съел прибыль): сделки не было — запись
//!   убирается из учёта (ledger::discard), причина — в журнал (как попытка BingX ↔ DEX, закрытая до ордера, только
//!   журнал), вызывающий пишет её один раз на смену причины;
//! - отказ ПОСЛЕ отправки (откат в блоке, не попала в блок): правило шлюза (rules_apply.rs: журнал, exec.*, счётчик
//!   ошибок, StopVenue/StopAll; повтор не делаем), газ — в затраты, сделка Closed; исход неизвестен (OutcomeUnknown) —
//!   площадка на паузе, бот выясняет исход сам (cycle_outcome.rs, решение 233, дополнение, п. 4): «в блоке» — учёт по
//!   факту и Closed, как исполненный; «окончательно не исполнено» — Closed, денег не стоил; откат в блоке — газ в
//!   затраты, Closed; не выяснен (нет «чем найти», сроки не заданы, человек, срок вышел) — Halted до ручной проверки.
//!
//! Решение 236, дополнение (техлид 09.11): газ approve перед циклом и чаевые канала — в затраты (курсом BNB адаптера);
//! approve уже в блоке, а цикл не отправлен — сделка остаётся в учёте с газом approve, Closed (не discard).
//! Кто вызывает: core/cycle_watch.rs.
//! От чего зависит: core/{cycle_plan, cycle_outcome, ledger, deal, cycle_fact (учёт факта и газа ошибки), executor (buy_gate), coin_key, rules_apply, gas_stats, risk}.rs,
//! gateway, core/types.
//! Настройки: через вызываемые (dry.enabled, signal.route_cooldown_s, правила шлюза, risk.outcome_poll_s, risk.outcome_max_s).

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{CycleTradeRequest, CycleTradeResult};
use crate::gateway::contract::Venue;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::cycle_outcome;
use super::cycle_plan::{self, CyclePlan};
use super::deal::{Deal, Step};
use super::engine::Core;

/// Что вышло.
pub enum Outcome {
    /// Сделка была (исполнена, откатилась, не попала в блок, исход неизвестен) — в учёте и на «Сделках».
    Done,
    /// Сделки не было — причина (для журнала).
    Refused(String),
    /// По базовой монете уже идёт сделка.
    Busy,
}

/// Ведёт сделку цикла. Принимает: ядро, план. Возвращает: Outcome. Ошибок нет.
pub async fn run(core: &Core, plan: CyclePlan) -> Outcome {
    let d = match cycle_plan::direction(core, &plan.cycle) {
        Ok(d) => d,
        Err(why) => return Outcome::Refused(why),
    };
    let key = super::coin_key::CoinKey::of(&d.asset);
    if !super::coin_ride::take(core, &key) {
        return Outcome::Busy;
    }
    let out = deal(core, plan, d).await;
    super::coin_ride::free_active(core, &key);
    out
}

pub fn submission_ok(
    core: &Core,
    dir: &crate::core::types::Direction,
    account: &crate::core::types::DexAccountId,
) -> Result<(), String> {
    if !super::cycle_watch::enabled(core, &dir.buy_on) {
        return Err("Исполнение циклов площадки выключено".to_string());
    }
    super::risk::can_open(core, dir)?;
    super::executor::buy_gate(core)?;
    if super::dex_account::of_direction_now(core, dir).as_ref() != Some(account) {
        return Err("Кошелёк цикла изменился после расчёта".to_string());
    }
    Ok(())
}

/// Тело run (под замком монеты).
async fn deal(core: &Core, plan: CyclePlan, d: crate::core::types::Direction) -> Outcome {
    let v = d.buy_on.clone();
    let guard_core = core.clone();
    let guard_dir = d.clone();
    let account = plan.account.clone();
    let pinned_cash = plan.physical_cash;
    let base = plan.cycle.base;
    let check = move || {
        let cash =
            crate::settings::cycle_cash::read(&guard_core.inner.deps.settings, &guard_dir.buy_on.0);
        cash.and_then(|p| {
            if p.filter(|p| p.token == base) != pinned_cash {
                return Err("Расчётная валюта цикла изменилась после подбора суммы".into());
            }
            submission_ok(&guard_core, &guard_dir, &account)
        })
        .map_err(|why| {
            GatewayError::new(
                ErrorCode::NotConfigured,
                Some(guard_dir.buy_on.clone()),
                why,
            )
        })
    };
    if let Err(e) = check() {
        return Outcome::Refused(e.message);
    }
    let plan_json = serde_json::to_value(&plan).unwrap_or_default();
    let mut deal = super::ledger::open(
        core,
        &d,
        plan_json,
        plan.profit_usd,
        Some(plan.account.clone()),
    );
    deal.note(format!(
        "План цикла DEX ↔ DEX: вход {} {t}, ожидаемо {} {t}, граница {} {t}, чистая {} {t} (≈ {} {}), {}",
        plan.input,
        plan.quote.output,
        plan.min_out,
        plan.quote.net_base,
        plan.profit_usd.round_dp(4),
        // Решение арбитра 29.11.2026: прибыль плана — в единице учёта (курс кассы → USDT, cycle_ledger.rs).
        crate::settings::evm_profiles::LEDGER_QUOTE,
        plan.quote.form,
        t = d.asset.ticker,
    ));
    let req = CycleTradeRequest {
        venue: v.clone(),
        deal_id: deal.id.clone(),
        cycle: plan.cycle.clone(),
        input: plan.input,
        min_out: plan.min_out,
    };
    let x = match super::dex_account::venue_deal(core, &deal.id, &v).await {
        Ok(x) => x,
        Err(why) => {
            super::ledger::discard(core, &deal.id);
            return Outcome::Refused(why);
        }
    };
    match crate::gateway::cycle_guard::scope(check, x.dex_cycle_trade(req.clone())).await {
        Ok(r) => {
            super::risk::on_ok(core, &v);
            super::cycle_fact::filled(core, &mut deal, r).await;
            Outcome::Done
        }
        // Решение 236, дополнение: разрешение (approve) уже в блоке, а цикл не отправлен — газ approve потрачен: сделка
        // остаётся в учёте с этой затратой (иначе газ терялся вместе с записью), Closed.
        Err(e)
            if e.tx.is_none()
                && e.code != ErrorCode::OutcomeUnknown
                && e.approve_gas().is_some() =>
        {
            super::cycle_fact::spend(core, &mut deal, plan.quote.bnb_usdt, &e).await;
            let why = format!("цикл не отправлен после approve: {}", e.message);
            super::ledger::finish(core, &mut deal, Step::Closed, &why).await;
            Outcome::Done
        }
        Err(e) if e.tx.is_none() && e.code != ErrorCode::OutcomeUnknown => {
            super::ledger::discard(core, &deal.id);
            Outcome::Refused(e.message)
        }
        Err(e) => {
            sent_failed(core, &mut deal, &plan, (&x, &req), e).await;
            Outcome::Done
        }
    }
}

/// Отказ после отправки: правило шлюза (без повтора); исход известен (откат, не попала) — газ в затраты, Closed;
/// исход неизвестен — бот выясняет его сам (cycle_outcome.rs, решение 233, дополнение, п. 4), затем settle_unknown.
async fn sent_failed(
    core: &Core,
    deal: &mut Deal,
    plan: &CyclePlan,
    (x, req): (&Arc<dyn Venue>, &CycleTradeRequest),
    e: GatewayError,
) {
    let v = deal.direction.buy_on.clone();
    let _ = super::rules_apply::on_error(core, cycle_outcome::OP, &v, Some(&deal.id), &e, 1).await;
    if e.code != ErrorCode::OutcomeUnknown {
        super::cycle_fact::spend(core, deal, plan.quote.bnb_usdt, &e).await;
        let why = format!("цикл не исполнился: {}", e.message);
        return super::ledger::finish(core, deal, Step::Closed, &why).await;
    }
    let found = cycle_outcome::resolve(core, &deal.id, &v, x, req, &e).await;
    settle_unknown(core, deal, plan.quote.bnb_usdt, &e, found).await;
}

/// Что делает: сделка цикла после выяснения исхода (решение 233, дополнение, п. 4). «В блоке» — как обычный исполненный
/// цикл (filled); «окончательно не исполнено» — цикл не исполнен, денег не стоил, Closed; откат в блоке — газ найденной
/// транзакции в затраты, Closed; nonce занят нашей отменой в блоке (TxNotIncluded с хешем отмены) — газ отмены в
/// затраты (spend: cancel_gas_bnb), Closed; не выяснен — газ из исходной ошибки, Halted (ручная проверка), как раньше. Газ исходной
/// ошибки при найденном итоге не считается: найденный итог несёт полный факт (иначе газ вошёл бы дважды).
/// Принимает: ядро, сделку, курс BNB плана, исходную ошибку, итог выяснения. Ошибок нет.
pub async fn settle_unknown(
    core: &Core,
    deal: &mut Deal,
    bnb_usdt: Decimal,
    e: &GatewayError,
    found: Option<GatewayResult<CycleTradeResult>>,
) {
    match found {
        Some(Ok(r)) if cycle_outcome::not_executed(&r) => {
            let why = r.trade.executor.clone().unwrap_or_default();
            deal.note(format!(
                "Исход цикла выяснен ботом: не исполнен, газа нет ({why})"
            ));
            deal.buy = Some(r.trade);
            let step_why = "цикл не исполнен — транзакции не в блоке, денег не стоил";
            super::ledger::finish(core, deal, Step::Closed, step_why).await;
        }
        Some(Ok(r)) => {
            super::risk::on_ok(core, &deal.direction.buy_on);
            deal.note(format!(
                "Исход цикла выяснен ботом: в блоке, tx {}",
                r.trade.venue_ref
            ));
            super::cycle_fact::filled(core, deal, r).await;
        }
        Some(Err(x)) => {
            super::cycle_fact::spend(core, deal, bnb_usdt, &x).await;
            let why = format!("цикл не исполнился (выяснено ботом): {}", x.message);
            super::ledger::finish(core, deal, Step::Closed, &why).await;
        }
        None => {
            super::cycle_fact::spend(core, deal, bnb_usdt, e).await;
            let why = format!("цикл: исход неизвестен — ручная проверка ({})", e.message);
            super::ledger::finish(core, deal, Step::Halted, &why).await;
        }
    }
}
