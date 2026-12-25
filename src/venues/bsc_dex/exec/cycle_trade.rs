//! Файл: venues/bsc_dex/exec/cycle_trade.rs
//! Что делает: сделка цикла DEX ↔ DEX (решение 124) — вход контракта Venue::dex_cycle_trade. Вход и граница minOut уже
//! посчитаны ядром (core/cycle_plan.rs: бюджет, размер, порог прибыли). Здесь: гейт dex_dex.execute (решение 86) →
//! пулы цикла перечитываются на голове одним Multicall3 (quote/cycle_legs.rs fresh, решение 83) → пересчёт на входе
//! (влияние крючка вне измеренной лесенки — оценка, факт — проба eth_simulateV1 всего цикла; «335 (лесенка влияния)»):
//! ожидаемый выход не ниже границы → курсы (USDT за базовую и за BNB) → форма (exec/cycle_gate.rs): исполнитель
//! ArbExecutor (exec/cycle_exec.rs) или бандл свопов (exec/cycle_bundle_trade.rs) → итог подписывается исполнителем
//! (решение 121 B7: «свой сборщик: цикл …»). Отправка — ОДИН раз, без повторов (стартовое правило Тиграна).
//! Решение 438: при канале sequencer с окном (send/pool_cond_mode.rs wanted; решение 439 — только режим pools) на том
//! же блоке перечтения читается условие пулов маршрута (knownAccounts) — его берёт исполнитель; пометка условия
//! остаётся в executor после подписи.
//! Решение 566: сигнал режима займа (cycle.flash) — форма Flash (exec/cycle_flash.rs), баланс базы кошелька не
//! читается (И12); заёмщика нет — отказ «режим сменился» (cycle_gate::form_of).
//! Кто вызывает: venue.rs (dex_cycle_trade).
//! От чего зависит: exec/{cycle_gate, cycle_exec, cycle_bundle_trade, cycle_steps, pool_cond_read, result}.rs,
//! send/pool_cond_mode.rs, quote/{cycle_legs,
//! cycle_cost, cycle}.rs, wallet/{nonce, balances, signer}.rs.
//! Настройки: dex_dex.execute; через вызываемые — verify.*, exec.executor_address, dex_dex.min_profit_usd, send.*.

use crate::core::types::{CycleTradeRequest, CycleTradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::quote::{Quoting, cycle, cycle_cost};
use super::super::send::pool_cond_mode;
use super::super::wallet::nonce::Nonces;
use super::super::wallet::{balances, signer};
use super::cycle_gate::{self, Form};
use super::txs::Env;
use super::{cycle_bundle_trade, cycle_exec, cycle_steps, pool_cond_read};

/// Подпись исполнителя цикла через ArbExecutor (решение 121 B7).
pub const BY_CYCLE_EXECUTOR: &str = "свой сборщик: цикл через исполнитель";
/// Подпись исполнителя цикла бандлом (решение 84).
pub const BY_CYCLE_BUNDLE: &str = "свой сборщик: цикл бандлом";
/// Решение 566: подпись исполнителя цикла займа (заёмщик FlashCycle).
pub const BY_CYCLE_FLASH: &str = "свой сборщик: цикл на займе";

/// Сделка цикла. Принимает: котировку, окружение отправки, очередь кошелька, запрос ядра. Возвращает: итог с фактом.
/// Ошибки: NoRoute (гейт закрыт, цикл не исполним, проба откатилась), QuoteMismatch (ниже границы, газ съел прибыль),
/// StaleData (пулы не перечитаны), InsufficientBalance, NotConfigured, узел, каналы, SwapReverted / TxNotIncluded /
/// OutcomeUnknown (с фактом транзакции) — всё с подписью «[свой сборщик: цикл …]».
pub async fn trade(
    q: &Quoting,
    env: &Env,
    nonces: &Nonces,
    req: CycleTradeRequest,
) -> GatewayResult<CycleTradeResult> {
    let ctx = &q.ctx;
    cycle_gate::require_execute(ctx)?;
    super::super::closed::cycle::check(ctx, &env.stats).await?; // решение 667: все строители закрыты для кругов — без узла и разрешений
    if req.input <= rust_decimal::Decimal::ZERO || req.min_out <= req.input {
        let why = format!(
            "граница цикла некорректна: вход {}, minOut {} (minOut должен быть больше входа)",
            req.input, req.min_out
        );
        return Err(ctx.err(ErrorCode::Internal, why));
    }
    let want = pool_cond_mode::wanted(ctx);
    let (mut legs, _block, conds) = pool_cond_read::fresh(q, &req.cycle, want).await?;
    // Решение «335 (лесенка влияния)», ревью Н4/Б1: сумма цикла вне измеренной лесенки крючка — не отказ, а оценка
    // (quote/hook_curve.rs open). Отдельной пробы квотером нет: перед отправкой весь цикл исполняется пробой
    // eth_simulateV1 на голове (exec/cycle_exec.rs, exec/cycle_bundle_trade.rs) — крючки исполняются на точной сумме,
    // итог не ниже minOut, иначе сделки нет (до отправки, без газа). Проба квотером дала бы тот же отказ (minOut —
    // граница ядра) и лишний круг до узла.
    open(&mut legs);
    let expected = cycle::eval(ctx, &legs, req.input)?.usdt;
    cycle_exec::below(ctx, expected, req.min_out)?;
    let (rates, source_at) = cycle_cost::rates_observed(q, req.cycle.base).await?;
    let rate_deadline = (|| {
        if !ctx.settings.matrix_tips_enabled() || q.lag.check(ctx).is_err() {
            return None;
        }
        let head = env.heads.fresh(ctx).ok()?;
        cycle_rate_deadline(
            &ctx.text("venue.quote_asset").ok()?,
            &ctx.text(crate::settings::net_currency::KEY).ok()?,
            source_at,
            head.received_at,
            ctx.int("feed.stale_after_ms").ok()?,
        )
    })();
    let wallet = signer::address(ctx)?;
    // Решение 566 (И12): режим займа деньги кошелька не берёт — баланс базы не нужен.
    let have = match req.cycle.flash {
        None => balances::token_units(ctx, req.cycle.base, wallet).await?,
        Some(_) => alloy_primitives::U256::MAX,
    };
    let need = cycle_steps::units(ctx, req.input, legs[0].dec_in)?;
    if have < need {
        let why = format!(
            "у кошелька {have} единиц {} — меньше входа цикла {need}",
            req.cycle.base_ticker
        );
        return Err(ctx.err(ErrorCode::InsufficientBalance, why));
    }
    let ledger = super::ledger_exec::holders(&legs); // решение 580, Н10: держатели ног Ledger до передачи ног
    let (res, by) = match cycle_gate::form_of(ctx, &legs, req.cycle.flash.is_some())? {
        Form::Flash(b, x) => (
            super::cycle_flash::trade(q, env, nonces, &req, legs, (b, x, rates, rate_deadline)).await,
            BY_CYCLE_FLASH,
        ),
        Form::Executor(x) => (
            cycle_exec::trade(q, env, nonces, &req, legs, (x, rates, conds, rate_deadline)).await,
            BY_CYCLE_EXECUTOR,
        ),
        Form::Bundle => (
            cycle_bundle_trade::trade(q, env, nonces, &req, legs, rates).await,
            BY_CYCLE_BUNDLE,
        ),
    };
    match res {
        Ok(mut r) => {
            // Решение 438: пометка условия пулов (exec/cycle_exec.rs) — после подписи через «; », как в result::by.
            r.trade.executor = Some(match r.trade.executor.take() {
                Some(note) => format!("{by}; {note}"),
                None => by.to_string(),
            });
            Ok(r)
        }
        Err(e) => {
            super::ledger_exec::note(ctx, &ledger, &e).await;
            // Решение 233 (дополнение, п. 4): подпись — и в «чем найти» (у исхода неизвестен с фактом транзакции), чтобы
            // итог позднего выяснения подписался так же (exec/swap_rebuild.rs, exec/bundle_rebuild.rs — result::by).
            let mut e = super::swap_ctx::who(e, by);
            e.message = format!("[{by}] {}", e.message);
            Err(e)
        }
    }
}

/// Решение «335 (лесенка влияния)», ревью 2 Н4 / ревью 3 Н-е: лесенка крючка шагов цикла — оценка вне измеренного
/// (quote/hook_curve.rs open); факт — проба eth_simulateV1 всего цикла. Общая для живого и сухого цикла
/// (exec/cycle_dry.rs) — сухой отражает живой. Ошибок нет.
pub fn open(legs: &mut [super::super::quote::route_calc::Leg]) {
    for l in legs {
        l.usable.hook.open = true;
    }
}

/// Решение 530: срок курса цикла — только когда расчётная монета `cash` = валюте сети `net` (dex.net_currency).
fn cycle_rate_deadline(
    cash: &str,
    net: &str,
    source_at: Option<chrono::DateTime<chrono::Utc>>,
    head_at: chrono::DateTime<chrono::Utc>,
    max_age_ms: u64,
) -> Option<std::time::Instant> {
    if cash != net {
        return None;
    }
    crate::gateway::tip_budget::ProfitBudget::deadline(source_at?.min(head_at), max_age_ms)
}

#[cfg(test)]
mod cycle_rate_tests {
    use super::cycle_rate_deadline;
    use chrono::{Duration, Utc};

    #[test]
    fn fresh_head_cannot_renew_an_old_rate_or_relabel_cash() {
        let now = Utc::now();
        let old = now - Duration::seconds(12);
        assert!(cycle_rate_deadline("USDT", "USDT", Some(old), now, 5000).is_none());
        assert!(cycle_rate_deadline("USDT", "USDT", Some(now), old, 5000).is_none());
        assert!(cycle_rate_deadline("USDC", "USDT", Some(now), now, 5000).is_none());
        assert!(cycle_rate_deadline("USDT", "USDT", None, now, 5000).is_none());
        assert!(cycle_rate_deadline("USDT", "USDT", Some(now), now, 5000).is_some());
        // Решение 530: другая сеть со своей валютой — тот же путь.
        assert!(cycle_rate_deadline("USDC", "USDC", Some(now), now, 5000).is_some());
    }
}
