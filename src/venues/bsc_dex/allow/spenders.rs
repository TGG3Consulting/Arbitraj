//! Файл: venues/bsc_dex/allow/spenders.rs
//! Что делает: решение 586 — кому кошелёк мог выдать разрешение и используется ли получатель сейчас.
//! Получатели DEX сделок: все адреса текущих настроек области «DEX» этой DEX (Permit2, роутеры, модули, хранилища —
//! куда именно идёт approve, решает вид пула, exec/*; лишний адрес даёт остаток 0 и в список не попадает) и адреса
//! прежних значений из истории — «(было)». Внутри Permit2 — INNER.
//! «Используется сейчас» — адрес есть в ЛЮБОЙ текущей настройке каталога этой площадки (общие, площадка, её DEX), это
//! текущий исполнитель кошелька, его заёмщик, или пул реестра. Настройки, которых в каталоге уже нет
//! (exec.executor_address, решение 132), не считаются: в базе от них остался первый исполнитель.
//! Кто вызывает: allow/{pairs, revoke}.rs. От чего зависит: ctx*.rs, settings, allow/past.rs, pools/registry.rs.
//! Настройки: dex.permit2, dex.universal_router, dex.router [DEX] и все адреса области «DEX».

use alloy_primitives::Address;

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::catalog;
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::super::ctx_place::own_dex;
use super::super::exec::executor;
use super::super::pools::registry::Registry;
use super::past::{self, addresses};

/// Настройка адреса Permit2 своей DEX.
pub const PERMIT2: &str = "dex.permit2";
/// Получатели внутри Permit2 (второй адрес wallet/approve.rs all / missing: Universal Router, у модулей V3 — dex.router).
const INNER: [&str; 2] = ["dex.universal_router", "dex.router"];

/// Получатель-кандидат: адрес и откуда он (для экрана).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spender {
    pub addr: Address,
    pub role: String,
}

/// Получатели одной DEX: кому идёт ERC-20 approve и кому — разрешение внутри Permit2.
#[derive(Debug, Clone, Default)]
pub struct Dex {
    pub id: String,
    pub direct: Vec<Spender>,
    pub inner: Vec<Spender>,
}

fn push(to: &mut Vec<Spender>, addr: Address, role: String) {
    if !to.iter().any(|s| s.addr == addr) {
        to.push(Spender { addr, role });
    }
}

/// Текущие значения каталога, действующие на площадке окружения: (имя, область, адреса). Ошибки: как dex_suffix.
fn current(ctx: &Ctx) -> GatewayResult<Vec<(String, Scope, Vec<Address>)>> {
    let suffix = ctx.dex_suffix()?;
    let own = |s: &Scope| match s {
        Scope::Global => true,
        Scope::Venue(v) => v == ctx.place.id,
        Scope::Dex(id) => own_dex(id, suffix.as_deref()),
        _ => false,
    };
    let all = ctx.settings.all().into_iter();
    Ok(all.filter(|(n, s, _)| own(s) && catalog::find(n).is_some()).map(|(n, s, v)| (n, s, addresses(&v))).collect())
}

/// Ошибка базы словами. Ошибок нет.
pub fn db(ctx: &Ctx, why: String) -> crate::gateway::errors::GatewayError {
    ctx.err(ErrorCode::Internal, why)
}

/// Получатели DEX сделок `ids`: текущие, затем прежние. Ошибки: база, dex_suffix.
pub async fn of_dex(ctx: &Ctx, ids: &[String]) -> GatewayResult<Vec<Dex>> {
    let now = current(ctx)?;
    let mut out = Vec::new();
    for id in ids {
        let scope = Scope::Dex(id.clone());
        let mut d = Dex { id: id.clone(), ..Default::default() };
        let old = ctx.settings.history_in(None, Some(scope.to_key()), u32::MAX).await;
        let old = old.map_err(|e| db(ctx, format!("история настроек {id} не прочитана: {e}")))?;
        let mut put = |name: &str, addr: Address, was: &str| {
            push(&mut d.direct, addr, format!("{name} [{id}]{was}"));
            if INNER.contains(&name) {
                push(&mut d.inner, addr, format!("{name} [{id}]{was}"));
            }
        };
        for (name, _, list) in now.iter().filter(|(_, s, _)| *s == scope) {
            list.iter().for_each(|a| put(name, *a, ""));
        }
        for h in &old {
            let name = h["name"].as_str().unwrap_or_default();
            [&h["old"], &h["new"]].into_iter().flat_map(addresses).for_each(|a| put(name, a, " (было)"));
        }
        out.push(d);
    }
    Ok(out)
}

/// Исполнители площадки: текущий кошелька и все прежние (allow/past.rs). Ошибки: база, запись кошелька.
pub async fn executors(ctx: &Ctx) -> GatewayResult<Vec<Spender>> {
    let mut out = Vec::new();
    if let Some(x) = executor::address(ctx)? {
        push(&mut out, x, "исполнитель кошелька".into());
    }
    for p in past::of(ctx).await.map_err(|e| db(ctx, e))? {
        push(&mut out, p.addr, format!("прежний исполнитель кошелька (запись {})", p.day));
    }
    Ok(out)
}

/// Все Permit2 площадки: текущие и прежние (список и проверка адреса Permit2 при отзыве). Ошибки: база, dex_suffix.
pub async fn permit2(ctx: &Ctx) -> GatewayResult<Vec<Address>> {
    let mut out: Vec<Address> = current(ctx)?.into_iter().filter(|(n, ..)| n == PERMIT2).flat_map(|(.., a)| a).collect();
    let old = ctx.settings.history(Some(PERMIT2.into()), u32::MAX).await;
    let old = old.map_err(|e| db(ctx, format!("история {PERMIT2} не прочитана: {e}")))?;
    out.extend(old.iter().flat_map(|h| [&h["old"], &h["new"]]).flat_map(addresses));
    out.sort();
    out.dedup();
    Ok(out)
}

/// Кого бот использует сейчас: адреса текущих настроек площадки, исполнитель и заёмщик кошелька; пул — по реестру.
pub struct Used {
    settings: Vec<Address>,
    permit2: Vec<Address>,
}

impl Used {
    /// Снимок текущих получателей. Ошибки: запись кошелька, dex_suffix.
    pub fn read(ctx: &Ctx) -> GatewayResult<Self> {
        let now = current(ctx)?;
        let permit2 = now.iter().filter(|(n, ..)| n == PERMIT2).flat_map(|(.., a)| a.clone()).collect();
        let mut settings: Vec<Address> = now.into_iter().flat_map(|(.., a)| a).collect();
        settings.extend(executor::address(ctx)?);
        settings.extend(ctx.borrower().into_iter().flat_map(|(b, x, _)| [b, x]));
        Ok(Self { settings, permit2 })
    }

    /// Используется ли получатель. `via` — Permit2, внутри которого выдано: через прежний Permit2 бот не платит.
    pub fn has(&self, reg: &Registry, spender: Address, via: Option<Address>) -> bool {
        if via.is_some_and(|p| !self.permit2.contains(&p)) {
            return false;
        }
        self.settings.contains(&spender) || reg.contains(&PoolRef::Contract(spender))
    }
}

/// Прежний ли это получатель: исполнитель из истории кошельков или адрес из истории настроек. Сейчас он не
/// используется (Used::has — раньше), поэтому и ждущая продажи сделка его не возьмёт. Ошибки: база.
pub async fn former(ctx: &Ctx, spender: Address) -> GatewayResult<bool> {
    if past::of(ctx).await.map_err(|e| db(ctx, e))?.iter().any(|p| p.addr == spender) {
        return Ok(true);
    }
    let all = ctx.settings.history(None, u32::MAX).await;
    let all = all.map_err(|e| db(ctx, format!("история настроек не прочитана: {e}")))?;
    Ok(all.iter().flat_map(|h| [&h["old"], &h["new"]]).any(|v| addresses(v).contains(&spender)))
}
