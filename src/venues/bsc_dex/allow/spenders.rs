//! Файл: venues/bsc_dex/allow/spenders.rs
//! Что делает: решение 586 — кому кошелёк мог выдать разрешение.
//! Получатели DEX сделок: все адреса текущих настроек области «DEX» этой DEX (Permit2, роутеры, модули, хранилища —
//! куда именно идёт approve, решает вид пула, exec/*; лишний адрес даёт остаток 0 и в список не попадает) и адреса
//! прежних значений из истории — «(было)». Внутри Permit2 — INNER.
//! Кого бот использует сейчас — allow/used.rs. Получатели вне настроек (роутеры Hashflow и KyberSwap) — allow/sources.rs.
//! Кто вызывает: allow/{pairs, read, revoke, used}.rs. От чего зависит: ctx*.rs, settings, allow/{past, sources}.rs.
//! Настройки: dex.permit2, smart.permit2, INNER и все адреса области «DEX»; sources::EXTERNAL [площадка].

use alloy_primitives::Address;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::catalog;
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::super::ctx_place::own_dex;
use super::super::exec::executor;
use super::past::{self, addresses};
use super::sources::{self, EXTERNAL, SMART_INNER};

/// Настройки адреса Permit2: своей DEX и умного режима (exec/universal.rs).
pub const PERMIT2: [&str; 2] = ["dex.permit2", "smart.permit2"];
/// Получатели внутри Permit2 (второй адрес wallet/approve.rs all / missing / at_block: Universal Router, у модулей V3 —
/// dex.router, у Puzzle Ranges — dex.quoter, exec/ranges_wallet.rs).
const INNER: [&str; 3] = ["dex.universal_router", "dex.router", "dex.quoter"];

/// Получатель-кандидат: адрес и откуда он (для экрана).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spender {
    pub addr: Address,
    pub role: String,
}

/// Получатели одной DEX: кому идёт ERC-20 approve и кому — разрешение внутри Permit2. `all` — внешние источники: для
/// любой монеты сделок.
#[derive(Debug, Clone, Default)]
pub struct Dex {
    pub id: String,
    pub all: bool,
    pub direct: Vec<Spender>,
    pub inner: Vec<Spender>,
}

fn push(to: &mut Vec<Spender>, addr: Address, role: String) {
    if !to.iter().any(|s| s.addr == addr) {
        to.push(Spender { addr, role });
    }
}

/// Текущие значения каталога, действующие на площадке окружения: (имя, область, адреса). Ошибки: как dex_suffix.
pub(super) fn current(ctx: &Ctx) -> GatewayResult<Vec<(String, Scope, Vec<Address>)>> {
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
    out.push(external(ctx, &now).await?);
    Ok(out)
}

/// Получатели внешних источников (allow/sources.rs): текущие, прежние, вне настроек. Ошибки: база.
async fn external(ctx: &Ctx, now: &[(String, Scope, Vec<Address>)]) -> GatewayResult<Dex> {
    let mut d = Dex { all: true, ..Default::default() };
    let mut put = |name: &str, addr: Address, was: &str| {
        if EXTERNAL.contains(&name) {
            push(&mut d.direct, addr, format!("{name}{was}"));
        } else if name == SMART_INNER {
            push(&mut d.inner, addr, format!("{name}{was}"));
        }
    };
    for (name, _, list) in now {
        list.iter().for_each(|a| put(name, *a, ""));
    }
    let key = Scope::Venue(ctx.place.id.to_string()).to_key();
    let old = ctx.settings.history_in(None, Some(key), u32::MAX).await;
    for h in &old.map_err(|e| db(ctx, format!("история настроек площадки не прочитана: {e}")))? {
        let name = h["name"].as_str().unwrap_or_default();
        [&h["old"], &h["new"]].into_iter().flat_map(addresses).for_each(|a| put(name, a, " (было)"));
    }
    for (addr, role, _) in sources::outside(ctx) {
        push(&mut d.direct, addr, role.into());
    }
    Ok(d)
}

/// Откуда введённый адрес, если бот его знает: текущая настройка, вне настроек, исполнители. Ошибки: база.
pub async fn label(ctx: &Ctx, addr: Address) -> GatewayResult<Option<String>> {
    if let Some((_, role, _)) = sources::outside(ctx).into_iter().find(|(a, ..)| *a == addr) {
        return Ok(Some(role.into()));
    }
    if let Some(s) = executors(ctx).await?.into_iter().find(|s| s.addr == addr) {
        return Ok(Some(s.role));
    }
    let now = current(ctx)?.into_iter().find(|(.., a)| a.contains(&addr));
    Ok(now.map(|(n, s, _)| format!("{n} [{}]", s.to_key())))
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

pub(super) fn is_permit2(name: &str) -> bool {
    PERMIT2.contains(&name)
}

/// Все Permit2 площадки: текущие и прежние (список и проверка адреса Permit2 при отзыве). Ошибки: база, dex_suffix.
pub async fn permit2(ctx: &Ctx) -> GatewayResult<Vec<Address>> {
    let mut out: Vec<Address> = current(ctx)?.into_iter().filter(|(n, ..)| is_permit2(n)).flat_map(|(.., a)| a).collect();
    for name in PERMIT2 {
        let old = ctx.settings.history(Some(name.into()), u32::MAX).await;
        let old = old.map_err(|e| db(ctx, format!("история {name} не прочитана: {e}")))?;
        out.extend(old.iter().flat_map(|h| [&h["old"], &h["new"]]).flat_map(addresses));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Прежний ли это получатель: исполнитель из истории кошельков или адрес из истории настроек. Сейчас он не
/// используется (allow/used.rs has — раньше), поэтому и ждущая продажи сделка его не возьмёт. Ошибки: база.
pub async fn former(ctx: &Ctx, spender: Address) -> GatewayResult<bool> {
    if past::of(ctx).await.map_err(|e| db(ctx, e))?.iter().any(|p| p.addr == spender) {
        return Ok(true);
    }
    let all = ctx.settings.history(None, u32::MAX).await;
    let all = all.map_err(|e| db(ctx, format!("история настроек не прочитана: {e}")))?;
    Ok(all.iter().flat_map(|h| [&h["old"], &h["new"]]).any(|v| addresses(v).contains(&spender)))
}
