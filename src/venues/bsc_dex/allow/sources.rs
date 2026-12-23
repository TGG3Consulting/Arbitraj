//! Файл: venues/bsc_dex/allow/sources.rs
//! Что делает: решение 586 (критика, п. 2) — получатели разрешений вне DEX маршрутов сделок. Список собран по местам,
//! где бот выдаёт approve или требует готовое разрешение (тест allow/tests_sources.rs сверяет его с кодом):
//! - EXTERNAL — настройки площадки с адресами кассы или своего модуля внешнего источника (RFQ, книги, умный режим);
//!   в строках есть и другие роли — их остаток 0, в список они не попадают;
//!   tristero.contracts — только здесь: в spenders.rs PERMIT2 его нет, в строках есть и роутер Tristero (отзыв внутри
//!   Permit2 ушёл бы на него);
//! - роутер Hashflow — реестр config/hashflow_routers.json (hashflow.rs router): настройки нет, approve ему бот сам не
//!   шлёт (hashflow/routing.rs — без разрешения источник пропускается), поэтому отзыв при торговле запрещён;
//! - роутер KyberSwap — только из ответа API (kyberswap/router_seen.rs, виденные с запуска).
//!
//! Кто вызывает: allow/spenders.rs. От чего зависит: ctx.rs, hashflow.rs, venues/kyberswap/router_seen.rs.
//! Настройки: hashflow.trading, exec.via_kyber (используется ли получатель сейчас); имена EXTERNAL.

use alloy_primitives::Address;

use crate::venues::kyberswap::router_seen;

use super::super::ctx::Ctx;
use super::super::hashflow;

/// Настройки площадки с адресами получателей внешних источников.
pub const EXTERNAL: [&str; 21] = [
    "smart.permit2",
    "airswap.contracts",
    "bopamm.roles",
    "clipper.pools",
    "dexalot.roles",
    "epsilon.contracts",
    "epsilon.openocean_contracts",
    "fermi.executor",
    "gladius.roles",
    "hanji.executor",
    "kipseli.firm_target",
    "native_rfq.roles",
    "pancakex.contracts",
    "raindex.books",
    "renegade.roles",
    "ryze.router",
    "swaap.roles",
    "textile.contracts",
    "tokenlon.contracts",
    "tristero.contracts",
    "zeroex.wallet",
];
/// Получатель внутри Permit2 умного режима (exec/universal.rs).
pub const SMART_INNER: &str = "smart.universal_router";
/// Откуда адрес роутера KyberSwap (показывается на экране).
pub const KYBER: &str = "роутер KyberSwap (адрес только из ответа API, в настройках его нет)";
/// Откуда адрес роутера Hashflow.
pub const HASHFLOW: &str = "роутер Hashflow (реестр config/hashflow_routers.json, в настройках его нет)";

/// Получатели, которых нет в настройках: (адрес, откуда, используется ли сейчас). Ошибок нет: нет размещения Hashflow
/// в сети или сеть не задана — его строки нет.
pub fn outside(ctx: &Ctx) -> Vec<(Address, &'static str, bool)> {
    let on = |name: &str| ctx.flag(name).unwrap_or(false);
    let hashflow = ctx.chain_id().and_then(|c| hashflow::router(c).ok());
    let mut out: Vec<_> = hashflow.map(|a| (a, HASHFLOW, on("hashflow.trading"))).into_iter().collect();
    let kyber = on("exec.via_kyber");
    out.extend(router_seen::all().into_iter().map(|a| (a, KYBER, kyber)));
    out
}
