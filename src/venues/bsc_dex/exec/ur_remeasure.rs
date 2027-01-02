//! Файл: venues/bsc_dex/exec/ur_remeasure.rs
//! Что делает: решение 248 (техлид 10.11 по поручению Тиграна, кейс SMARS 10.11, сделка 20261110050248465SMARS:
//! «[свой сборщик: прямой] проба сделки перед отправкой: шаг 0 откатился — код 3: execution reverted: 0x849eaf98» на
//! каждом повторе до продажи руками) — пере-замер решения 247 и для прямого и умного пути (Universal Router).
//! 1) check: проба плана (exec/precheck_sim.rs run) откатилась «мало на выходе» (exec/ur_short.rs: V2/V3/Stable/
//!    Infinity/V4 TooLittleReceived, ExecutionFailed(BalanceTooLow)) у продажи выхода — монета во внеочередную
//!    перепроверку налогов (как 247 п. Б; дополнение 10.11 — и кошельком сделки, t78: его итог только для этой сделки, check/recheck.rs coins_by), вызывающий получает исходную ошибку для пере-замера; иначе — как раньше.
//! 2) measure: та же продажа (тот же кошелёк, количество, маршрут), собранная заново на текущем блоке с минимумом
//!    1 ед. у каждого шага (0 запрещён: exec/plan.rs) и проверкой баланса «база + сумма этих минимумов», симулируется
//!    от кошелька сделки поверх живого блока — с реального баланса кошелька, без пополнения от пула (exec/dry_fund.rs
//!    здесь не участвует); реальный выход R = баланс выходного токена кошелька после execute − до него (два balanceOf
//!    в том же симулированном блоке). Граница = min(R, выход при налоге, наблюдённом в сети) — та же, что у
//!    исполнителя (exec/executor/remeasure.rs bound_text); граница уходит ядру (exec/exit_gap.rs — решение 248 п. 2).
//!    Условия ядра есть (TradeRequest.remeasure) и граница ≥ floor — план отправки: минимумы шагов 1 ед., проверка
//!    баланса BALANCE_CHECK_ERC20 = база + граница × (1 − exec.dex_slippage_pct) (решение 40: проверка реально
//!    полученного в той же транзакции — защита от сэндвича по всему пути; промежуточные минимумы её не усиливают, а
//!    с налогом выше модели откатывают шаг 0, как у SMARS). Ниже floor или условий нет — отказ с числами.
//!    Повторная проба не нужна: тот же план, тот же блок, отличается только граница проверки баланса, M ≤ R.
//!
//! Кто вызывает: exec/trade_direct.rs, exec/trade_smart.rs.
//! От чего зависит: exec/{precheck_sim, ur_short, exit_gap, exit_tax, plan, chain, txs}.rs, exec/executor/remeasure.rs (граница,
//! minOut), check/{emitter, probe_calls, sim_base, recheck}.rs, num.rs, ctx.rs.
//! Настройки: exec.dex_slippage_pct [bsc_dex].

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::TradeRequest;
use crate::gateway::errors::{GatewayError, GatewayResult};
use crate::storage::journal::Level;

use super::super::check::emitter;
use super::super::check::probe_calls as pc;
use super::super::check::recheck::By;
use super::super::check::sim_base::Base;
use super::super::num;
use super::super::pools::registry::Entry;
use super::chain::Step;
use super::executor::remeasure::{bound_text_in, bounded, new_min_out};
use super::plan::Plan;
use super::txs::Env;
use super::{exit_gap, exit_tax, precheck_sim, ur_short};

/// Проба плана перед отправкой. Возвращает: None — проба прошла (как precheck_sim::emitters); Some(ошибка) — продажа
/// выхода откатилась «мало на выходе»: вызывающий собирает план с минимумами 1 ед. и зовёт measure. Ошибки: как
/// precheck_sim::emitters (иной откат, срок, чужой пул, узел).
pub async fn check(
    env: &Env,
    req: &TradeRequest,
    p: &Plan,
    entries: &[&Entry],
    at: Base,
) -> GatewayResult<Option<GatewayError>> {
    let ctx = &env.ctx;
    let res = precheck_sim::run(ctx, p, at, &[]).await?;
    // Решение 607: селектор — и в error.data ответа (exec/ur_short.rs exit_short), не только в returnData и тексте.
    let Some(name) = ur_short::exit_short(req, &res) else {
        return ur_short::judged(req, &res, precheck_sim::judge(ctx, &res, entries).await);
    };
    let Err(mut orig) = precheck_sim::judge(ctx, &res, entries).await else {
        return Ok(None);
    };
    orig.message = format!(
        "{} (Universal Router {name} — мало на выходе)",
        orig.message
    );
    // Решение 247, п. Б (и 248): модель налога монеты не сошлась с сетью — внеочередная перепроверка.
    let native = exit_gap::untaxed(ctx, &req.asset);
    if let Some(a) = req.asset.contract.filter(|_| !native) {
        // Дополнение 10.11: перепроверка — и кошельком сделки; его итог — только для её продажи (check/deal_taxes.rs).
        let by = env.ctx.account.clone().map(|account| By {
            account,
            deal: req.deal_id.clone(),
        });
        env.wake.sale(a, req.route.as_ref(), by); // решение 750: и монеты перевёрнутых пулов маршрута
        let msg = format!(
            "{} {}: откат продажи выхода «мало на выходе» ({name}) — монета в перепроверку налогов (решения 247 п. Б, 248); общие — кошельком «Пробы», для продажи сделки — кошельком сделки «{}»",
            req.deal_id,
            req.asset.ticker,
            env.ctx.wallet_name()
        );
        ctx.log(Level::Info, "dex.tax_recheck", msg, None).await;
    }
    // Решение 607 (дополнение): повтор не разрешён ядром, а у нативной монеты закрывать нечего — замер не нужен.
    if native && req.remeasure.is_none() {
        let why = "нативная монета, повтор не разрешён ядром — без пере-замера";
        return Err(add(orig, why));
    }
    Ok(Some(orig))
}

/// Минимум 1 ед. у каждого шага (план замера и отправки после пере-замера). Ошибок нет.
pub fn unit_mins<'a>(steps: impl IntoIterator<Item = &'a mut Step>) {
    for s in steps {
        s.order.min_out = U256::from(1u8);
    }
}

/// Замер и план отправки. Принимает: окружение, запрос, план с минимумами шагов 1 ед. (собран заново после
/// unit_mins), пулы маршрута, его базовый блок, по долям (ожидаемый выход, модельный налог %), (прежняя сумма
/// минимумов, decimals USDT), исходную ошибку отката. Возвращает: план отправки (баланс — база + новый минимум) и строку
/// для хронологии. Ошибки: исходная с числами замера (откат, чужой пул, ниже floor, условий ядра нет), узел, настройки.
#[allow(clippy::too_many_arguments)]
pub async fn measure(
    env: &Env,
    req: &TradeRequest,
    probe: Plan,
    entries: &[&Entry],
    at: Base,
    exp: &[(Decimal, Decimal)],
    (old, usdt_dec): (U256, u8),
    orig: GatewayError,
) -> GatewayResult<(Plan, String, Decimal)> {
    let ctx = &env.ctx;
    let bal = pc::balance(probe.wallet, probe.token_out, probe.wallet);
    // Решение 614: тем же запросом — остатки монеты у кошелька и первых пулов (налог продажи).
    let reads = exit_tax::Reads::route(ctx, entries, &req.asset, (probe.wallet, probe.router));
    let mut around = vec![bal];
    around.extend(reads.iter().flat_map(|r| r.calls()));
    let res = match precheck_sim::run(ctx, &probe, at, &around).await {
        Ok(r) => r,
        Err(e) => {
            let why = format!("пере-замер не выполнен — {}", e.message);
            return Err(add(orig, &why));
        }
    };
    let n = probe.approvals.len();
    let e = n + around.len();
    let ours = |i: usize| i <= n || i == e || i == e + 1; // чтение монеты откатилось — только «налог не измерен»
    if let Some((_, r)) = res.iter().enumerate().find(|(i, r)| ours(*i) && !r.ok()) {
        let why = format!(
            "пере-замер: симуляция с минимумами 1 ед. откатилась — {}",
            r.why()
        );
        return Err(add(orig, &why));
    }
    let (Some(before), Some(exec), Some(after)) = (res.get(n), res.get(e), res.get(e + 1)) else {
        return Err(add(orig, "пере-замер: нет итогов симуляции"));
    };
    if let Err(why) = emitter::check(ctx, entries, &exec.logs).await {
        return Err(add(orig, &format!("пере-замер: {why}")));
    }
    let got = match (pc::u256(before), pc::u256(after)) {
        (Some(b), Some(a)) if a >= b => a - b,
        _ => {
            return Err(add(
                orig,
                "пере-замер: баланс выхода не читается или уменьшился",
            ));
        }
    };
    let Some(real) = num::to_decimal(got, usdt_dec) else {
        return Err(add(orig, "пере-замер: выход не число"));
    };
    let seen = req.remeasure.as_ref().and_then(|r| r.tax_seen_pct);
    let unit = exit_gap::sold_in(ctx, req);
    let (bound, head) = bound_text_in(exp, real, seen, &unit);
    // Решения 248, 609, 614: граница по замеру и налог той же пробы — ядру (закрыть ли монету для входа).
    let tax = reads.and_then(|r| r.tax(&res[n + 1..e], exec, &res[e + 2..]));
    Box::pin(exit_gap::report(ctx, &env.stats, req, exp, bound, tax)).await;
    let Some(rm) = req.remeasure.as_ref() else {
        let why = format!(
            "{head} — повтор с новым минимумом не разрешён ядром (первая продажа сделки или продажа без порога)"
        );
        return Err(add(orig, &why));
    };
    if bound < rm.floor {
        let why = format!(
            "{head} — граница ниже {} {unit} (порог убытка, по которому решено продать), повтор не сделан",
            rm.floor.round_dp(6).normalize()
        );
        return Err(bounded(add(orig, &why), rm, bound, exp, &unit));
    }
    let slip = ctx.dec("exec.dex_slippage_pct")?;
    let Some(m) = new_min_out(req, rm, bound, slip, usdt_dec) else {
        return Err(add(
            orig,
            &format!("{head} — новый минимум 0, обмен без минимума не отправляется"),
        ));
    };
    let plan = probe.with_min_total(ctx, m)?;
    let d = |u: U256| num::to_decimal(u, usdt_dec).unwrap_or_default().normalize();
    let line = format!(
        "{head}, новый минимум выхода {} {unit} (проверка баланса Universal Router; был {}; минимумы шагов 1 ед.; допуск {slip}%)",
        d(m),
        d(old)
    );
    let msg = format!(
        "{} {} {}: {line} (решение 248)",
        req.deal_id, req.qty, req.asset.ticker
    );
    ctx.log(Level::Warn, "dex.remeasure", msg, None).await;
    Ok((plan, line, bound))
}

/// Дописывает к ошибке строку пере-замера. Ошибок нет.
fn add(mut e: GatewayError, what: &str) -> GatewayError {
    e.message = format!("{}; {what}", e.message);
    e
}
