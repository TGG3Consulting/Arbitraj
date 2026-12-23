//! Файл: venues/bsc_dex/allow/used.rs
//! Что делает: решение 586 — используется ли получатель сейчас: адрес есть в ЛЮБОЙ текущей настройке каталога этой
//! площадки (общие, площадка, её DEX), это текущий исполнитель кошелька, его заёмщик, роутер вне настроек при
//! включённой торговле им (allow/sources.rs) или пул реестра. Настройки, которых в каталоге уже нет
//! (exec.executor_address, решение 132), не считаются: в базе от них остался первый исполнитель.
//! Кто вызывает: allow/{read, revoke}.rs. От чего зависит: allow/{spenders, sources}.rs, exec/executor, pools/registry.rs.
//! Настройки: все адреса каталога этой площадки (allow/spenders.rs current).

use alloy_primitives::Address;

use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::exec::executor;
use super::super::pools::registry::Registry;
use super::sources;
use super::spenders::{current, is_permit2};

/// Кого бот использует сейчас: адреса текущих настроек площадки, исполнитель и заёмщик кошелька, роутеры вне настроек
/// (allow/sources.rs) при включённой торговле ими; пул — по реестру.
pub struct Used {
    settings: Vec<Address>,
    permit2: Vec<Address>,
}

impl Used {
    /// Снимок текущих получателей. Ошибки: запись кошелька, dex_suffix.
    pub fn read(ctx: &Ctx) -> GatewayResult<Self> {
        let now = current(ctx)?;
        let permit2 = now.iter().filter(|(n, ..)| is_permit2(n)).flat_map(|(.., a)| a.clone()).collect();
        let mut settings: Vec<Address> = now.into_iter().flat_map(|(.., a)| a).collect();
        settings.extend(executor::address(ctx)?);
        settings.extend(sources::outside(ctx).into_iter().filter(|(.., on)| *on).map(|(a, ..)| a));
        settings.extend(ctx.borrower().into_iter().flat_map(|(b, x, _)| [b, x]));
        Ok(Self { settings, permit2 })
    }

    /// Используется ли получатель. `via` — Permit2, внутри которого выдано: через прежний Permit2 бот не платит.
    pub fn has(&self, reg: &Registry, spender: Address, via: Option<Address>) -> bool {
        if via.is_some_and(|p| !self.permit2.contains(&p)) {
            return false;
        }
        self.settings.contains(&spender) || pool(reg, spender)
    }
}

/// Пул реестра с этим адресом: свой контракт, общий контракт нескольких пар или биржа Uniswap V1 одной из сторон
/// (exec/uniswap_v1_plan.rs: разрешение — бирже входной монеты, у пары через две биржи её нет в ссылке пула).
fn pool(reg: &Registry, addr: Address) -> bool {
    reg.contains(&PoolRef::Contract(addr))
        || reg.snapshot().iter().any(|e| {
            e.pool.reference.address() == addr
                || matches!(&e.pool.state, PoolState::UniswapV1(s) if s.markets.iter().flatten().any(|m| m.address == addr))
        })
}
