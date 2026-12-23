//! Файл: venues/bsc_dex/allow/spenders.rs
//! Что делает: решение 586 — кому кошелёк мог выдать разрешение (получатели-кандидаты экрана «Разрешения») и
//! используется ли получатель сейчас. Источники — только настройки и записи: по DEX сделок бота — адреса настроек
//! области «DEX», на которые бот выдаёт approve (KEYS: Permit2, роутер/модуль, квотер-роутер, хранилище), их прежние
//! значения из истории настроек (отмечены «(было)»), Universal Router — получатель внутри Permit2; исполнитель
//! кошелька; dex.settlement_contract площадки; пулы маршрутов сделок (прямой approve пулу).
//! «Используется сейчас» — адрес совпадает с текущим значением этих настроек у любой DEX площадки, с исполнителем
//! кошелька или пул есть в реестре: отзыв такого разрешения сломал бы следующую сделку (выдаётся заново — лишний газ).
//! Кто вызывает: allow/read.rs (список), allow/revoke.rs (запрет отзыва используемого).
//! От чего зависит: ctx.rs, settings (история), pools/{dex_rules, registry}.rs, exec/executor (адрес исполнителя).
//! Настройки: dex.permit2, dex.router, dex.quoter, dex.vault, dex.universal_router [DEX], dex.settlement_contract.

use alloy_primitives::Address;

use crate::core::types::PoolRef;
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::super::exec::executor;
use super::super::pools::{dex_rules, registry::Registry};

/// Настройки области «DEX» — адреса, которым кошелёк выдаёт ERC-20 approve (wallet/approve.rs, fork_*; Permit2 — его
/// собственным approve, роутеры форков и прямые модули — dex.router, FeeRouter Motoswap — dex.quoter, хранилища — dex.vault).
pub const KEYS: [&str; 4] = ["dex.permit2", "dex.router", "dex.quoter", "dex.vault"];
/// Получатель внутри Permit2 (Permit2.approve(токен, UR, …), wallet/approve.rs).
pub const UR: &str = "dex.universal_router";
/// Адрес сетевого контракта площадки (connection_approve.rs).
pub const SETTLEMENT: &str = "dex.settlement_contract";

/// Получатель-кандидат: адрес, откуда он (для экрана) и Permit2 ли это (его разрешения читаются и внутри).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spender {
    pub addr: Address,
    pub role: String,
    pub permit2: bool,
}

/// Адреса настройки области: текущее (если задано) и прежние из истории (новые первыми). Ошибок нет: база не
/// ответила — только текущее.
pub async fn values(ctx: &Ctx, key: &str, scope: Scope) -> (Option<Address>, Vec<Address>) {
    let now = match &scope {
        Scope::Dex(id) => ctx.dex_addr(key, id).ok(),
        _ => ctx.addr(key).ok(),
    };
    let rows = ctx.settings.history_in(Some(key.to_string()), Some(scope.to_key()), u32::MAX).await.unwrap_or_default();
    let mut past = Vec::new();
    for v in rows.iter().flat_map(|r| [&r["old"], &r["new"]]) {
        if let Some(a) = v.as_str().and_then(|s| s.parse::<Address>().ok())
            && !a.is_zero()
            && Some(a) != now
            && !past.contains(&a)
        {
            past.push(a);
        }
    }
    (now, past)
}

/// Кандидаты по DEX сделок: KEYS (текущие и прежние) и UR (получатели внутри Permit2), плюс исполнитель кошелька и
/// сетевой контракт площадки. Возвращает: (получатели ERC-20, получатели внутри Permit2). Ошибок нет.
pub async fn of(ctx: &Ctx, dex: &[String]) -> (Vec<Spender>, Vec<Spender>) {
    let (mut direct, mut inner) = (Vec::new(), Vec::new());
    for id in dex {
        for key in KEYS {
            let (now, past) = values(ctx, key, Scope::Dex(id.clone())).await;
            let permit2 = key == KEYS[0];
            push(&mut direct, now, &past, format!("{key} [{id}]"), permit2);
        }
        let (now, past) = values(ctx, UR, Scope::Dex(id.clone())).await;
        push(&mut inner, now, &past, format!("{UR} [{id}]"), false);
    }
    let (now, past) = values(ctx, SETTLEMENT, Scope::Venue(ctx.venue().0)).await;
    push(&mut direct, now, &past, SETTLEMENT.to_string(), false);
    if let Ok(Some(x)) = executor::address(ctx) {
        push(&mut direct, Some(x), &[], "исполнитель кошелька".to_string(), false);
    }
    (direct, inner)
}

fn push(to: &mut Vec<Spender>, now: Option<Address>, past: &[Address], role: String, permit2: bool) {
    let all = now.iter().map(|a| (*a, role.clone())).chain(past.iter().map(|a| (*a, format!("{role} (было)"))));
    for (addr, role) in all {
        if !to.iter().any(|s| s.addr == addr) {
            to.push(Spender { addr, role, permit2 });
        }
    }
}

/// Используется ли получатель сейчас: текущее значение KEYS (у ERC-20) или UR (внутри Permit2) у любой DEX площадки,
/// исполнитель кошелька, сетевой контракт площадки, пул в реестре. Ошибок нет.
pub fn in_use(ctx: &Ctx, reg: &Registry, spender: Address, permit2: bool) -> bool {
    let keys: &[&str] = if permit2 { &[UR] } else { &KEYS };
    let by_dex = dex_rules::for_ui(ctx)
        .iter()
        .any(|f| keys.iter().any(|k| ctx.dex_addr(k, &f.family).ok() == Some(spender)));
    by_dex
        || (!permit2
            && (ctx.addr(SETTLEMENT).ok() == Some(spender)
                || executor::address(ctx).ok().flatten() == Some(spender)
                || reg.contains(&PoolRef::Contract(spender))))
}
