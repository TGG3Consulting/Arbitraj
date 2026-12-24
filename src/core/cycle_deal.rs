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
//! Решение 567 (К5, С10, К8): режим займа (plan.cycle.flash) — без замка монеты; ошибки после отправки — по кошельку
//! цикла (cycle_errors.rs), не по площадке. Решения 569, 573: крючки области (cycle_hooks.rs) — сигнал «отправка
//! началась» (X > 1), резерв дневного лимита (day_reserve.rs), запись сделки в учёт до подачи (Б5).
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
    run_signal(core, plan, None).await
}

/// Решение 573: run с сигналом «отправка началась» (X > 1, cycle_wallets.rs launch). Решение 567 (К5): режим займа
/// (plan.cycle.flash) замок монеты не берёт — деньги не кошелька, транзакция атомарна; режим кошелька — как раньше.
/// Принимает: ядро, план, сигнал. Возвращает: Outcome. Ошибок нет.
pub async fn run_signal(core: &Core, plan: CyclePlan, sig: Option<tokio::sync::oneshot::Sender<()>>) -> Outcome {
    let d = match cycle_plan::direction(core, &plan.cycle) {
        Ok(d) => d,
        Err(why) => return Outcome::Refused(why),
    };
    if plan.cycle.flash.is_some() {
        return deal(core, plan, d, sig).await;
    }
    let key = super::coin_key::CoinKey::of(&d.asset);
    if !super::coin_ride::take(core, &key) {
        return Outcome::Busy;
    }
    let out = deal(core, plan, d, sig).await;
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
    // Решение 573: при X > 1 кошелёк сделки — любой из списка строки (выбран cycle_wallets.rs), допуск — его паузы;
    // X = 1 — как раньше.
    let multi = super::cycle_wallets::multi(core, &dir.buy_on);
    if multi {
        super::risk::can_open_as(core, dir, Some(account.clone()))?;
    } else {
        super::risk::can_open(core, dir)?;
    }
    super::executor::buy_gate(core)?;
    if multi {
        if !super::cycle_wallets::in_list(core, &dir.buy_on, account) {
            return Err("Кошелёк цикла изменился после расчёта".to_string());
        }
    } else if super::dex_account::of_direction_now(core, dir).as_ref() != Some(account) {
        return Err("Кошелёк цикла изменился после расчёта".to_string());
    }
    Ok(())
}

/// Тело run (под замком монеты; режим займа — без него).
async fn deal(
    core: &Core,
    plan: CyclePlan,
    d: crate::core::types::Direction,
    sig: Option<tokio::sync::oneshot::Sender<()>>,
) -> Outcome {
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
    let mut plan_json = serde_json::to_value(&plan).unwrap_or_default();
    // Решение 573 (Я4): худший убыток — в план до первой подачи (резерв дневного лимита после перезапуска).
    if super::cycle_hooks::reserved(core, &plan)
        && let Some(p) = plan_json.as_object_mut()
    {
        let w = super::cycle_hooks::estimate(&plan);
        p.insert(super::day_reserve::PLAN_FIELD.into(), serde_json::json!(w));
    }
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
        super::cycle_plan_flash::net(&plan.quote),
        plan.profit_usd.round_dp(4),
        // Решение 530: прибыль плана — в валюте сети площадки DEX цикла (cycle_ledger.rs).
        super::net_cash::label_venue(core, &d.buy_on),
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
    // Решения 569, 573: крючки области (сигнал «принято», резерв дневного лимита, запись сделки до подачи).
    let h = match super::cycle_hooks::prepare(core, &plan, &deal, sig) {
        Ok(h) => h,
        Err(why) => {
            super::ledger::discard(core, &deal.id);
            return Outcome::Refused(why);
        }
    };
    let persisted = h.persisted.clone();
    let work = x.dex_cycle_trade(req.clone());
    let res = crate::gateway::cycle_guard::scope_with(check, h.accepted, h.spend, work).await;
    let out = settle(core, &mut deal, &plan, (&x, &req), res, &persisted).await;
    super::day_reserve::free(core, &deal.id);
    out
}

/// Итог вызова адаптера (вынесено из deal — решение 573: снятие резерва после итога). Ошибок нет.
async fn settle(
    core: &Core,
    deal: &mut Deal,
    plan: &CyclePlan,
    (x, req): (&Arc<dyn Venue>, &CycleTradeRequest),
    res: GatewayResult<CycleTradeResult>,
    persisted: &std::sync::atomic::AtomicBool,
) -> Outcome {
    let v = deal.direction.buy_on.clone();
    match res {
        Ok(r) => {
            super::risk::on_ok(core, &v);
            if plan.cycle.flash.is_some() {
                super::cycle_errors::ok(core, &v, deal.dex_account.as_ref());
            }
            super::cycle_fact::filled(core, deal, r).await;
            Outcome::Done
        }
        // Решение 236, дополнение: разрешение (approve) уже в блоке, а цикл не отправлен — газ approve потрачен: сделка
        // остаётся в учёте с этой затратой (иначе газ терялся вместе с записью), Closed.
        Err(e)
            if e.tx.is_none()
                && e.code != ErrorCode::OutcomeUnknown
                && e.approve_gas().is_some() =>
        {
            super::cycle_fact::spend(core, deal, plan.quote.bnb_usdt, &e).await;
            let why = format!("цикл не отправлен после approve: {}", e.message);
            super::ledger::finish(core, deal, Step::Closed, &why).await;
            Outcome::Done
        }
        Err(e) if e.tx.is_none() && e.code != ErrorCode::OutcomeUnknown => {
            super::ledger::discard(core, &deal.id);
            super::cycle_hooks::discarded(core, &deal.id, persisted);
            Outcome::Refused(e.message)
        }
        Err(e) => {
            sent_failed(core, deal, plan, (x, req), e).await;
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
    // Решение 567 (С10, К8): режим займа — ошибки по кошельку цикла и пауза ключа (cycle_errors.rs); кошелька — как раньше.
    let k = super::cycle_state::key(&plan.cycle);
    if plan.cycle.flash.is_some() {
        super::cycle_errors::on_failed(core, deal, &k, &e).await;
    } else {
        let _ = super::rules_apply::on_error(core, cycle_outcome::OP, &v, Some(&deal.id), &e, 1).await;
        super::cycle_errors::missed(core, &v, &k, &e); // решение 627 (К13): невход закрытого круга — пауза ключа
    }
    if e.code != ErrorCode::OutcomeUnknown {
        super::cycle_fact::spend(core, deal, plan.quote.bnb_usdt, &e).await;
        return super::ledger::finish(core, deal, Step::Closed, &format!("цикл не исполнился: {}", e.message)).await;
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
