//! Файл: venues/bsc_dex/check/quoter_fee_router.rs
//! Что делает: решение 625 (К31) — «пара пускает прямой обмен или только свой роутер», по факту симуляций на одном блоке:
//! 1. прямой обмен шагом V2 исполнителя (check/quoter_fee_pair.rs direct). Прошёл — признак этой стороны снимается
//!    (pools/router_only.rs clear); откат проверкой K, запрет перевода монеты, несобранная симуляция — о роутере не говорят
//!    ничего, признак не меняется;
//! 2. только если прямой откатился иначе — тот же вход через dex.router с пустого кошелька (check/router_swap.rs). Не прошёл
//!    или не сдвинул резервы этой пары — ничего не меняется;
//! 3. роутер прошёл — ещё один прямой обмен с заведомо большой комиссией WIDE: проверку K он проходит у любой пары. Прошёл — пара
//!    открыта, а первый отказ был из-за заниженной комиссии записи (у форка другой текст отказа K): признака нет. Откатился —
//!    признак ставится.
//!
//! Обмен через роутер — он же свидетель условия (г) решения 560 для таких пар.
//! Кто вызывает: check/quoter_fee_pair.rs (условие г), check/router_scan.rs (фоновый проход). Перед ордером не зовётся.
//! От чего зависит: check/{quoter_fee_pair, router_swap}.rs, quote/v2_pair_sim.rs, pools/{router_only, v2_router_fee}.rs,
//! node/{call, rpc}.rs.
//! Настройки: dex.router [DEX]; dex.quoter_max_diff_pct [bsc_dex].

use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde_json::json;

use crate::gateway::errors::{GatewayError, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::super::pools::registry::Entry;
use super::super::pools::router_only::{self, Mark};
use super::super::pools::v2_router_fee;
use super::super::quote::v2_pair_sim::Sim;
use super::quoter_fee_pair::{self, NO_NODE};
use super::router_swap;

/// Заведомо большая комиссия шага, доли 1e-6: выход вдвое меньше расчётного — проверка K проходит при любой комиссии пары.
pub const WIDE: u32 = 500_000;

/// Как пара приняла обмен.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Прямой обмен прошёл (с комиссией записи или с WIDE).
    Direct,
    /// Прямой откатился, через dex.router на том же блоке — прошёл.
    Router,
    /// Откатились оба (пауза, запрет продажи) или роутер DEX не задан — о роутере не говорит.
    Refused,
    /// О роутере не говорит: откат проверкой K, запрет перевода монеты, симуляция не собрана.
    Unclear,
}

/// Хеш кода роутера на блоке. None — кода по адресу нет. Ошибки: узел.
pub async fn code(ctx: &Ctx, router: Address, block: u64) -> GatewayResult<Option<B256>> {
    let at = json!([router, call::block_tag(block)]);
    let code: Bytes = rpc::call(ctx, "eth_getCode", at).await?;
    Ok((!code.is_empty()).then(|| keccak256(&code)))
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
            opened(ctx, e, token_in, block).await;
            return Ok((sim, Way::Direct));
        }
        Sim::Failed(_) if !coin => {}
        _ => return Ok((sim, Way::Unclear)),
    }
    let Ok(router) = ctx.dex_addr("dex.router", e.family.id) else {
        return Ok((sim, Way::Refused));
    };
    let (own, passed) =
        router_swap::swap(ctx, e, block, (token_in, amount), router).await?;
    if !passed {
        return Ok((sim, Way::Refused));
    }
    let mut wide = e.clone();
    wide.pool.fee_pips = Some(WIDE);
    match quoter_fee_pair::direct(ctx, &wide, block, token_in, amount).await?.0 {
        Sim::Failed(_) => {}
        // Пара открыта: первый отказ — комиссия записи. Итог прежний («откатился иначе»), признак не ставится.
        Sim::Ok { .. } | Sim::Underpaid(_) => {
            opened(ctx, e, token_in, block).await;
            return Ok((sim, Way::Direct));
        }
        _ => return Ok((sim, Way::Unclear)),
    }
    let node = |e: GatewayError| (NO_NODE, e.message);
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

/// Сторона приняла прямой обмен: закрытых сторон не осталось — признак снят, строка в журнал. Ошибок нет.
async fn opened(ctx: &Ctx, e: &Entry, token_in: Address, block: u64) {
    if router_only::clear(ctx, &e.pool.reference, token_in) {
        let what = "закрытых сторон не осталось — признак «только свой роутер» снят";
        told(ctx, e, what, block).await;
    }
}

/// Строка журнала о смене признака. Ошибок нет.
async fn told(ctx: &Ctx, e: &Entry, what: &str, block: u64) {
    let msg = format!(
        "{}: {what} (блок {block}, решение 625)",
        v2_router_fee::title(e)
    );
    ctx.log(Level::Info, "dex.check", msg, None).await;
}
