//! Файл: venues/bsc_dex/pools/load_metric_ladder.rs
//! Что делает: решение 285 — «лесенка цен пула» Metric OMM на блоке (как WooFi, решение «122 F, 3, лесенка»): выход
//! САМОГО пула на лесенке объёмов dex.pmm_ladder_usd в обе стороны — проход 1: котируемая (USDT) → монета на суммах
//! лесенки; проход 2: монета → котируемая на полученных количествах. Ответ пула — через виртуальный квотер (решение 186,
//! contracts/VirtualQuoter.sol quoteMetric: пул исполняет свой swap, квотер откатывает всё в metricOmmSwapCallback с
//! дельтами), пачкой eth_call с подменой кода на одном блоке. Точка, где пул откатил (протухшая цена провайдера,
//! пауза, белый список расширения) или взял не весь вход (ликвидность кончилась), — край лесенки. Своих формул нет.
//! Решение 286: тот же проход для пулов iZiSwap / Biswap V3 (read_with с quoteIzi — load_izi.rs).
//! Решение 297: лесенка — только у пары, где котируемая = USDT площадки (tokens.rs usdt; load_woo_ladder.rs
//! usdt_quote), а не встречный токен записи (он бывает промежуточной монетой — WBNB). Решение 306: при
//! dex.pmm_ladder_counter = да — и пара не с USDT: суммы в котируемой по курсу к USDT (ladder_counter.rs amounts).
//! Уплотнение (29.11.2026, iziswap-base ETH): после каждого прохода — ladder_refine.rs (точки в серединах отрезков,
//! где интерполяция расходится с ответом пула больше dex.quoter_max_diff_pct; dex.pmm_ladder_refine_points [DEX]).
//! Кто вызывает: pools/load_metric.rs, pools/load_izi.rs, pools/ladder_refine.rs (ask).
//! От чего зависит: ctx.rs, node/rpc.rs, tokens.rs, registry.rs, quote/virtual_quoter.rs, ladder_counter.rs (amounts),
//! ladder_refine.rs, core/types.
//! Решение 497 (Р20): проход лесенки (ask с stop) шлёт сначала только первую сумму — у пустого направления пула один
//! откат eth_call на блок вместо N; при полном ответе остальные суммы второй пачкой на том же блоке.
//! Настройки: dex.pmm_ladder_usd, dex.pmm_ladder_counter, dex.pmm_ladder_refine_points [DEX] (не задана — лесенки нет,
//! пул без котировки; без уплотнения — как раньше).

use alloy_primitives::{Address, Bytes, U256};
use serde_json::{Value, json};

use crate::core::types::LadderPoint;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::quote::virtual_quoter;
use super::super::tokens::Tokens;
use super::ladder_counter;
use super::ladder_refine;
use super::registry::Registry;

/// Обе стороны лесенки на блоке. Принимает: окружение, токены, реестр (курс встречного к USDT, решение 306), id DEX,
/// пул, монету, котируемую (встречный токен пары), token0 САМОГО пула (порядок пула — для zeroForOne), тег.
/// Возвращает: (котируемая → монета, монета → котируемая); пусто — лесенки нет (не задана; котируемая не USDT
/// площадки и dex.pmm_ladder_counter не «да» или нет курса — ladder_counter.rs, решения 297 и 306). Суммы прохода 1 —
/// в единицах котируемой. Ошибки: узел, неверная dex.pmm_ladder_usd, код квотера не сверен (Internal).
#[allow(clippy::too_many_arguments)]
pub async fn read(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    id: &str,
    pool: Address,
    coin: Address,
    quote: Address,
    pool_token0: Address,
    tag: &str,
) -> GatewayResult<(Vec<LadderPoint>, Vec<LadderPoint>)> {
    let q = Quoter {
        name: "Metric",
        func: "quoteMetric",
        data: virtual_quoter::data_metric,
    };
    read_with(
        ctx,
        tokens,
        reg,
        id,
        pool,
        coin,
        quote,
        pool_token0,
        &json!(tag),
        q,
    )
    .await
}

/// Вызов виртуального квотера для прохода лесенки: имя вида (в тексте ошибок) и вход вызова (пул, zeroForOne в
/// порядке токенов пула, сумма) — quoteMetric (решение 285) или quoteIzi (решение 286; x2y = вход tokenX).
#[derive(Clone, Copy)]
pub struct Quoter {
    pub name: &'static str,
    /// Имя функции квотера (в тексте ошибки «ответ не по ABI …»).
    pub func: &'static str,
    pub data: fn(Address, bool, U256) -> Bytes,
}

/// Как read, но с заданным вызовом квотера (решение 286). Принимает: те же аргументы и квотер. Возвращает и ошибки —
/// как у read.
#[allow(clippy::too_many_arguments)]
pub async fn read_with(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    id: &str,
    pool: Address,
    coin: Address,
    quote: Address,
    pool_token0: Address,
    tag: &Value,
    q: Quoter,
) -> GatewayResult<(Vec<LadderPoint>, Vec<LadderPoint>)> {
    let amounts = ladder_counter::amounts(ctx, tokens, reg, id, quote).await?;
    if amounts.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    // Уплотнение (ladder_refine.rs): настройки — до обращения к узлу; не задана dex.pmm_ladder_refine_points — как раньше.
    let plan = ladder_refine::plan(ctx, id)?;
    let (zq, zc) = (quote == pool_token0, coin == pool_token0);
    let quote_in = pass(ctx, pool, zq, &amounts, tag, q).await?;
    let quote_in = ladder_refine::refine(ctx, pool, zq, tag, q, quote_in, plan.as_ref()).await?;
    let base_amounts: Vec<U256> = quote_in.iter().map(|p| p.amount_out).collect();
    let base_in = pass(ctx, pool, zc, &base_amounts, tag, q).await?;
    let base_in = ladder_refine::refine(ctx, pool, zc, tag, q, base_in, plan.as_ref()).await?;
    Ok((quote_in, base_in))
}

/// Ответ пула на одну сумму прохода: полный выход или край (пул откатил, взял не весь вход или отдал 0).
pub(super) enum Answer {
    Full(U256),
    Edge,
}

/// Один проход: quoteMetric(пул, направление, сумма) по суммам; точки — до первого отката пула, неполного входа или нуля.
/// Принимает: окружение, пул, zeroForOne пула, суммы, тег. Ошибки: узел (вся пачка или элемент — не откат пула),
/// BadResponse (ответ не по ABI), Internal (код квотера).
async fn pass(
    ctx: &Ctx,
    pool: Address,
    zero_for_one: bool,
    amounts: &[U256],
    tag: &Value,
    q: Quoter,
) -> GatewayResult<Vec<LadderPoint>> {
    let got = ask(ctx, pool, zero_for_one, amounts, tag, q, true).await?;
    let mut out: Vec<LadderPoint> = Vec::new();
    for (a, ans) in amounts.iter().zip(got) {
        let Answer::Full(o) = ans else { break };
        if a.is_zero() || out.last().is_some_and(|p| p.amount_in >= *a) {
            break;
        }
        out.push(LadderPoint {
            amount_in: *a,
            amount_out: o,
        });
    }
    Ok(out)
}

/// Ответы пула на суммы одной пачкой eth_call на одном блоке. Принимает: окружение, пул, zeroForOne пула, суммы, тег,
/// квотер, `stop` — прекратить разбор на первом крае (проход лесенки: ответы после края не смотрятся, как раньше).
/// Возвращает: ответы по порядку сумм (при `stop` — до первого края включительно). Ошибки: узел (вся пачка или элемент
/// — не откат пула), BadResponse (ответ не по ABI), Internal (код квотера).
/// Решение 497 (Р20, ETHCALL-reverts вариант А): при `stop` сначала одна первая сумма лесенки; край — сразу итог (один
/// откат вместо N, ответы после края всё равно отбрасывались); полный ответ — остальные суммы второй пачкой на том же
/// теге (тот же блок). Итог (точки и край) тот же, что у одной пачки. Без `stop` (ladder_refine.rs) — одна пачка.
pub(super) async fn ask(
    ctx: &Ctx,
    pool: Address,
    zero_for_one: bool,
    amounts: &[U256],
    tag: &Value,
    q: Quoter,
    stop: bool,
) -> GatewayResult<Vec<Answer>> {
    if !stop || amounts.len() < 2 {
        return ask_batch(ctx, pool, zero_for_one, amounts, tag, q, stop).await;
    }
    let mut first = ask_batch(ctx, pool, zero_for_one, &amounts[..1], tag, q, stop).await?;
    if !need_rest(&first) {
        return Ok(first);
    }
    first.extend(ask_batch(ctx, pool, zero_for_one, &amounts[1..], tag, q, stop).await?);
    Ok(first)
}

/// Нужна ли вторая пачка после первой суммы: да — первая сумма дала полный выход. Ошибок нет.
pub(super) fn need_rest(first: &[Answer]) -> bool {
    matches!(first.first(), Some(Answer::Full(_)))
}

/// Разобранный ответ квотера на сумму → ответ лесенки: выход > 0 при полном входе — Full; ноль или неполный вход —
/// Edge; не по ABI (None) — None. Ошибок нет.
pub(super) fn classify(decoded: Option<Result<U256, &'static str>>) -> Option<Answer> {
    match decoded? {
        Ok(o) if !o.is_zero() => Some(Answer::Full(o)),
        _ => Some(Answer::Edge),
    }
}

/// Одна пачка eth_call по суммам (прежнее тело ask). Принимает и возвращает — как ask. Ошибки — как ask.
async fn ask_batch(
    ctx: &Ctx,
    pool: Address,
    zero_for_one: bool,
    amounts: &[U256],
    tag: &Value,
    q: Quoter,
    stop: bool,
) -> GatewayResult<Vec<Answer>> {
    if amounts.is_empty() {
        return Ok(Vec::new());
    }
    let code = virtual_quoter::runtime().map_err(|m| ctx.err(ErrorCode::Internal, m))?;
    let at = virtual_quoter::address();
    let params: Vec<(&str, Value)> = amounts
        .iter()
        .map(|a| {
            let data = (q.data)(pool, zero_for_one, *a);
            (
                "eth_call",
                json!([{ "to": at, "input": data }, tag, { at.to_string(): { "code": code } }]),
            )
        })
        .collect();
    let got = rpc::batch(ctx, &params).await?;
    let mut out: Vec<Answer> = Vec::new();
    for (a, r) in amounts.iter().zip(got) {
        // Ревью t117: откат пула — ответ узла с текстом «execution reverted» (geth core/vm/errors.go; venues/bsc_dex
        // errors.rs from_rpc → SwapReverted) — край лесенки. Любая другая ошибка элемента пачки (связь, состояние блока
        // удалено, лимит узла) — лесенка недостоверна: ошибка наверх (пул не прочитан → valid = false до следующего чтения).
        let ans = match r {
            Err(e) if e.code == ErrorCode::SwapReverted => Answer::Edge,
            Err(e) => return Err(e),
            Ok(raw) => {
                let b = serde_json::from_str::<Bytes>(raw.get()).map_err(|e| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        format!("квотер {}: ответ не bytes: {e}", q.name),
                    )
                })?;
                // Ноль на выходе или пул взял не весь вход — ликвидность кончилась: край лесенки (classify).
                match classify(virtual_quoter::decode(&b, *a)) {
                    Some(ans) => ans,
                    None => {
                        return Err(ctx.err(
                            ErrorCode::BadResponse,
                            format!("квотер {}: ответ не по ABI {}", q.name, q.func),
                        ));
                    }
                }
            }
        };
        let edge = matches!(ans, Answer::Edge);
        out.push(ans);
        if stop && edge {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "load_metric_ladder_tests.rs"]
mod tests;
