//! Файл: venues/bsc_dex/allow/pairs.rs
//! Что делает: решение 586 — какие пары (монета, получатель) читать для экрана «Разрешения». Монеты кошелька: монеты
//! его сделок, расчётная монета, обёртка нативной, промежуточные, базовые DEX ↔ DEX и монеты подписки площадки.
//! Обычный список: монета сделки × получатели DEX её маршрутов и пулы; монеты оплаты (расчётная, обёртка,
//! промежуточные, базовые) × получатели всех DEX сделок; те и другие × внешние источники (allow/sources.rs); ВСЕ монеты кошелька × исполнители — текущий и прежние
//! (исполнитель берёт любую монету). «Проверить адрес»: все монеты кошелька × введённый адрес, ERC-20 и внутри каждого
//! Permit2 площадки. Заёмщика FlashCycle в списке нет: кошелёк ему разрешений не даёт — займ и разрешения внутри самого
//! контракта (contracts/FlashCycle.sol; exec/cycle_flash.rs approve не шлёт); ручной approve виден проверкой адреса.
//! Кто вызывает: allow/read.rs. От чего зависит: allow/spenders.rs, tokens.rs, pools/mids.rs, settings.
//! Настройки: venue.quote_asset, dex.native_wrapped, dex.intermediate_tokens, dex_dex.base_tokens.

use std::collections::HashSet;

use alloy_primitives::Address;

use crate::gateway::allowances::{AllowanceKind, AllowanceUse};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::spenders::{self, Dex, Spender};

/// Пара чтения: вид, монета, получатель, Permit2 (у вида permit2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub kind: AllowanceKind,
    pub token: Address,
    pub spender: Spender,
    pub via: Option<Address>,
}

/// Монеты кошелька: `spend` — чем платят (расчётная, обёртка, промежуточные, базовые), `known` — все известные.
#[derive(Debug, Clone, Default)]
pub struct Coins {
    pub spend: Vec<Address>,
    pub known: Vec<Address>,
}

/// Монеты кошелька (см. шапку). Ошибок нет: не заданная настройка — её монет нет.
pub fn coins(ctx: &Ctx, tokens: &Tokens, uses: &[AllowanceUse]) -> Coins {
    let mut spend: Vec<Address> = tokens.usdt(ctx).into_iter().chain(ctx.addr("dex.native_wrapped")).collect();
    for name in ["dex.intermediate_tokens", "dex_dex.base_tokens"] {
        spend.extend(ctx.settings.addresses(name, ctx.at()).unwrap_or_default());
    }
    unique(&mut spend);
    let mut known = spend.clone();
    known.extend(uses.iter().map(|u| u.token).chain(tokens.all().into_iter().map(|t| t.address)));
    unique(&mut known);
    Coins { spend, known }
}

fn unique(v: &mut Vec<Address>) {
    let mut seen = HashSet::new();
    v.retain(|a| seen.insert(*a));
}

/// Пары без повторов (первая роль получателя остаётся).
#[derive(Default)]
struct Set {
    seen: HashSet<(Address, Address, Option<Address>)>,
    out: Vec<Pair>,
}

impl Set {
    fn add(&mut self, token: Address, s: &Spender, via: Option<Address>) {
        if token != s.addr && self.seen.insert((token, s.addr, via)) {
            let kind = if via.is_some() { AllowanceKind::Permit2 } else { AllowanceKind::Erc20 };
            self.out.push(Pair { kind, token, spender: s.clone(), via });
        }
    }
}

/// Пары ERC-20 обычного списка. Ошибок нет.
pub fn erc20(uses: &[AllowanceUse], coins: &Coins, dex: &[Dex], executors: &[Spender]) -> Vec<Pair> {
    let mut set = Set::default();
    for t in &coins.known {
        executors.iter().for_each(|s| set.add(*t, s, None));
    }
    for t in &coins.spend {
        dex.iter().flat_map(|d| &d.direct).for_each(|s| set.add(*t, s, None));
    }
    for u in uses {
        dex.iter().filter(|d| d.all || u.dex.contains(&d.id)).flat_map(|d| &d.direct).for_each(|s| set.add(u.token, s, None));
        for a in &u.pools {
            let s = Spender { addr: *a, role: "пул маршрута".into() };
            coins.spend.iter().chain([&u.token]).for_each(|t| set.add(*t, &s, None));
        }
    }
    set.out
}

/// Пары внутри Permit2: у каких (монета, Permit2) есть остаток ERC-20 × получатели INNER DEX монеты (у монет оплаты —
/// всех DEX сделок). Ошибок нет.
pub fn inner(funded: &[(Address, Address)], uses: &[AllowanceUse], coins: &Coins, dex: &[Dex]) -> Vec<Pair> {
    let mut set = Set::default();
    for (token, permit2) in funded {
        let own = |d: &&Dex| d.all || coins.spend.contains(token) || uses.iter().any(|u| u.token == *token && u.dex.contains(&d.id));
        dex.iter().filter(own).flat_map(|d| &d.inner).for_each(|s| set.add(*token, s, Some(*permit2)));
    }
    set.out
}

/// Пары «проверить адрес»: все монеты кошелька, напрямую и внутри каждого Permit2; `label` — откуда адрес, если бот его
/// знает (spenders::label). Ошибок нет.
pub fn check(coins: &Coins, addr: Address, label: Option<String>, permit2: &[Address]) -> Vec<Pair> {
    let s = Spender { addr, role: label.unwrap_or_else(|| "введён вручную".into()) };
    let mut set = Set::default();
    for t in &coins.known {
        set.add(*t, &s, None);
        permit2.iter().filter(|p| **p != addr).for_each(|p| set.add(*t, &s, Some(*p)));
    }
    set.out
}

/// DEX маршрутов сделок без повторов и их получатели. Ошибки: база.
pub async fn dex_of(ctx: &Ctx, uses: &[AllowanceUse]) -> GatewayResult<Vec<Dex>> {
    let mut ids: Vec<String> = uses.iter().flat_map(|u| u.dex.iter().cloned()).collect();
    ids.sort();
    ids.dedup();
    spenders::of_dex(ctx, &ids).await
}
