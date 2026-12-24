//! Файл: venues/bsc_dex/check/quoter_fee_router.rs
//! Что делает: решение 625 (К31) — «пара пускает прямой обмен или только свой роутер», по факту двух симуляций на одном блоке:
//! 1. прямой обмен шагом V2 исполнителя (check/quoter_fee_pair.rs direct). Прошёл — признак пары снимается
//!    (pools/router_only.rs clear); откат проверкой K, запрет перевода монеты, несобранная симуляция — о роутере не говорят
//!    ничего, признак не меняется;
//! 2. только если прямой откатился иначе — тот же вход через dex.router с пустого кошелька. Прошёл и сдвинул резервы этой
//!    пары — признак ставится; не прошёл — ничего не меняется.
//!
//! Восемь вызовов обмена через роутер — это семь вызовов quote/v2_pair_calls.rs, где вход получает кошелёк, а вместо шага
//! исполнителя стоят approve роутеру и обмен роутера форка (exec/fork_swap.rs swap_data — та же calldata, что у сделки). Разбор —
//! тот же judge: отдала ли пара не меньше формулы V2 с комиссией записи. Он же — свидетель условия (г) решения 560 для таких пар.
//! Кошелёк — выдуманный адрес без кода и денег, вход даёт сама пара; транзакций нет.
//! Кто вызывает: check/quoter_fee_pair.rs (условие г), check/router_scan.rs (фоновый проход), тесты.
//! От чего зависит: check/{simulate, quoter_fee_pair, probe_calls}.rs, quote/{v2_pair_calls, v2_pair_quote, v2_pair_sim}.rs,
//! exec/fork_swap.rs, pools/{router_only, v2_router_fee}.rs, node/{call, rpc}.rs.
//! Настройки: dex.router [DEX]; dex.quoter_max_diff_pct [bsc_dex].

use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use rust_decimal::Decimal;
use serde_json::json;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::fork_swap;
use super::super::node::{call, rpc};
use super::super::pools::registry::Entry;
use super::super::pools::router_only::{self, Mark};
use super::super::pools::v2_router_fee;
use super::super::quote::v2_pair_sim::{self, Sim};
use super::super::quote::{v2_pair_calls, v2_pair_quote};
use super::probe_calls;
use super::quoter_fee_pair::{self, NO_NODE, UNBUILT};
use super::simulate::{self, Call, CallResult};

/// Место шага исполнителя в семи вызовах прямого обмена; здесь — approve, за ним обмен роутера.
const STEP: usize = 5;

/// Как пара приняла обмен.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Прямой обмен прошёл.
    Direct,
    /// Прямой откатился, через dex.router на том же блоке — прошёл.
    Router,
    /// Откатились оба (или роутер DEX не задан).
    Refused,
    /// О роутере не говорит: откат проверкой K, запрет перевода монеты, симуляция не собрана.
    Unclear,
}

/// Восемь вызовов обмена через роутер (см. шапку). Принимает: пару, токены входа и выхода, сумму, роутер и кошелёк.
/// Ошибки (текст): вызовы не кодируются.
pub fn build(
    pair: Address,
    (token_in, token_out): (Address, Address),
    amount: U256,
    (router, wallet): (Address, Address),
) -> Result<Vec<Call>, String> {
    let mut list = v2_pair_calls::build(pair, (token_in, token_out), 0, amount, (wallet, wallet))?;
    let path = [token_in, token_out];
    // Срок и минимум — не настройки: симуляция одна, в сеть ничего не уходит; отданное парой проверяет judge.
    let step = [
        probe_calls::approve(wallet, token_in, router, amount),
        Call {
            from: wallet,
            to: router,
            input: fork_swap::swap_data(amount, U256::from(1u8), &path, wallet, U256::MAX),
        },
    ];
    drop(list.splice(STEP..=STEP, step));
    Ok(list)
}

/// Разбор восьми итогов (чистая). Принимает: итоги, вход — token0 ли, сумму, дробь комиссии, допуск, %. Возвращает: итог
/// judge и прошёл ли обмен именно в этой паре (роутер не откатился, резервы пары сдвинулись). Ошибок нет.
pub fn judged(
    mut r: Vec<CallResult>,
    zero_in: bool,
    amount: U256,
    fee: (U256, U256),
    limit: Decimal,
) -> (Sim, bool) {
    if r.len() != v2_pair_calls::CALLS + 1 {
        return (Sim::Prep(format!("итогов симуляции {}", r.len())), false);
    }
    let approve = r.remove(STEP);
    if !approve.ok() {
        return (Sim::Prep(format!("approve: {}", approve.why())), false);
    }
    // Два слова резервов; третье — время последнего обмена.
    let reserves = |c: &CallResult| c.return_data.get(..64).map(<[u8]>::to_vec);
    let moved = reserves(&r[3]).is_some() && reserves(&r[3]) != reserves(&r[6]);
    let passed = r[STEP].ok() && moved;
    (v2_pair_sim::judge(&r, zero_in, amount, fee, limit), passed)
}

/// Хеш кода роутера на блоке. None — кода по адресу нет. Ошибки: узел.
pub async fn code(ctx: &Ctx, router: Address, block: u64) -> GatewayResult<Option<B256>> {
    let at = json!([router, call::block_tag(block)]);
    let code: Bytes = rpc::call(ctx, "eth_getCode", at).await?;
    Ok((!code.is_empty()).then(|| keccak256(&code)))
}

/// Обмен через роутер на блоке. Ошибки: слова исхода и текст (не собрано, узел).
async fn swap(
    ctx: &Ctx,
    e: &Entry,
    block: u64,
    (token_in, amount): (Address, U256),
    router: Address,
) -> Result<(Sim, bool), (&'static str, String)> {
    let zero_in = token_in == e.pool.token0;
    let token_out = if zero_in {
        e.pool.token1
    } else {
        e.pool.token0
    };
    let unbuilt = |w: String| (UNBUILT, w);
    let pair = v2_pair_quote::pair(ctx, e).map_err(|e| unbuilt(e.message))?;
    let (_, ratio) = v2_pair_quote::fee(ctx, e, token_in).map_err(|e| unbuilt(e.message))?;
    let limit = ctx
        .dec("dex.quoter_max_diff_pct")
        .map_err(|e| unbuilt(e.message))?;
    let who = (router, v2_pair_quote::owner());
    let calls = build(pair, (token_in, token_out), amount, who).map_err(unbuilt)?;
    let r = simulate::run_with(ctx, &calls, &[], &[], block)
        .await
        .map_err(|e| (NO_NODE, e.message))?;
    Ok(judged(r, zero_in, amount, ratio, limit))
}

/// Проверка стороны пары и её признак (см. шапку). Принимает: окружение, простую пару V2 (комиссия — из записи), блок, токен
/// входа, вход. Возвращает: итог обмена, который прошёл (или прямого), и как пара его приняла. Ошибки: слова исхода и текст —
/// симуляция не собрана или узел не ответил; признак тогда прежний.
pub async fn tried(
    ctx: &Ctx,
    e: &Entry,
    block: u64,
    token_in: Address,
    amount: U256,
) -> Result<(Sim, Way), (&'static str, String)> {
    let r = &e.pool.reference;
    let (sim, coin) = quoter_fee_pair::direct(ctx, e, block, token_in, amount).await?;
    match &sim {
        Sim::Ok { .. } | Sim::Underpaid(_) => {
            if router_only::clear(ctx, r, token_in) {
                told(
                    ctx,
                    e,
                    "прямой обмен прошёл — признак «только свой роутер» снят",
                    block,
                )
                .await;
            }
            return Ok((sim, Way::Direct));
        }
        Sim::Failed(_) if !coin => {}
        _ => return Ok((sim, Way::Unclear)),
    }
    let Ok(router) = ctx.dex_addr("dex.router", e.family.id) else {
        return Ok((sim, Way::Refused));
    };
    let (own, passed) = swap(ctx, e, block, (token_in, amount), router).await?;
    if !passed {
        return Ok((sim, Way::Refused));
    }
    let node = |e: crate::gateway::errors::GatewayError| (NO_NODE, e.message);
    let Some(code) = code(ctx, router, block).await.map_err(node)? else {
        return Ok((sim, Way::Refused));
    };
    let mark = Mark {
        router,
        code,
        token_in,
        block,
    };
    if router_only::set(ctx, r, mark) {
        let what = format!(
            "{} — прямой обмен откатился, через dex.router прошёл; шаг исполнителя и круги через неё закрыты",
            router_only::WHY
        );
        told(ctx, e, &what, block).await;
    }
    Ok((own, Way::Router))
}

/// Строка журнала о смене признака. Ошибок нет.
async fn told(ctx: &Ctx, e: &Entry, what: &str, block: u64) {
    let msg = format!(
        "{}: {what} (блок {block}, решение 625)",
        v2_router_fee::title(e)
    );
    ctx.log(Level::Info, "dex.check", msg, None).await;
}
