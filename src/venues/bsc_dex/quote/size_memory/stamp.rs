//! Файл: venues/bsc_dex/quote/size_memory/stamp.rs
//! Что делает: решение 642 — отпечаток всего, что читает счёт маршрута (quote/v2_fallback.rs ordinary) кроме самого вызова:
//! кошелёк и его исполнитель, готовые каналы, поколение настроек, номер головы, промежуточные и их налоги, граф и
//! наборы путей, отбор мелких пулов и по каждому пулу пар {монета, расчётная, промежуточные, обёртка нативной} —
//! состояние, факты проверок, вердикт глубины, код крючка, ворота исполнителя; запреты — счётчиком смен. Сравнение — по значениям, без хеша; факты
//! и граф — по указателю: ключ держит Arc, поэтому адрес не достанется другим данным.
//! Список сверен критиком до кода; его дополнения: обёртка в исполнителе (native), тикер подписки (от него признак
//! нативной монеты, via_pools.rs native), обёртка нативной в наборе токенов (мост курса, rate.rs observed), ответ
//! stamp.current() пулов Ambient и Fluid Lite (их голова различает и хеш блока).
//! Отпечатка нет (None) — монета без памяти: пул вне реестра (поколение 0), Ekubo с TWAMM (цена зависит от часов), не
//! известны расчётная монета или её decimals, срок набора путей задан нулём.
//! Кто вызывает: quote/size_memory/mod.rs, тест tests/size_quote_memory_642.rs.
//! От чего зависит: quote/mod.rs (Quoting), pools/{registry, graph_read, graph_cache, router_only, v4_native_gate}.rs, check/{state,
//! facts_use, hook_code}.rs, exec/executor/{mod, entry}.rs, send/{channels, ready}.rs.
//! Настройки: своих нет (поколение настроек — часть отпечатка).

use std::sync::Arc;

use alloy_primitives::Address;

use crate::core::types::{CheckState, PoolRef, PoolState, SendMethod, TokenTaxes};
use crate::settings::accounts::Wallet;
use crate::venues::bsc_dex::check::hook_code::{self, Seen};
use crate::venues::bsc_dex::check::{facts_use, state::PoolFacts};
use crate::venues::bsc_dex::exec::executor::{self, code::Version, entry};
use crate::venues::bsc_dex::pools::graph_snap::Bg;
use crate::venues::bsc_dex::pools::mids::Mid;
use crate::venues::bsc_dex::pools::registry::Entry;
use crate::venues::bsc_dex::pools::v4_native_gate::{self, Gate};
use crate::venues::bsc_dex::pools::{graph_read, router_only};
use crate::venues::bsc_dex::quote::{Quoting, route_cache};
use crate::venues::bsc_dex::send::{channels, ready};

/// Общие данные, равные только сами себе (сравнение указателя).
struct Same<T>(Arc<T>);

impl<T> PartialEq for Same<T> {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

/// Один пул набора.
#[derive(PartialEq)]
struct Mark {
    pool: PoolRef,
    generation: u64,
    /// Блок записи: идёт в DexRoute.block, хотя состояния не меняет.
    block: u64,
    valid: bool,
    asleep: bool,
    family: usize,
    facts: Same<PoolFacts>,
    /// Факт пробы с диска ещё годен (срок по часам).
    facts_fresh: bool,
    /// Вердикты глубины (своя память — гистерезис). Числа — функция состояний пулов и настроек, они уже в отпечатке.
    deep: Option<(bool, bool)>,
    hook: Option<Seen>,
    /// Голова пула Ambient / Fluid Lite каноническая; None — другой вид.
    head: Option<bool>,
    /// Свой роутер; шаг исполнителя; ворота нативного V4 для Universal Router и исполнителя.
    gates: [bool; 4],
}

/// Отпечаток входов счёта маршрута (см. шапку).
#[derive(PartialEq)]
pub struct Stamp {
    graph: Same<Bg>,
    venue: &'static str,
    account: Option<String>,
    wallet: Option<Wallet>,
    exec: Option<(Address, Option<Version>)>,
    native: bool,
    channels: Vec<(&'static str, SendMethod)>,
    settings: u64,
    /// Счётчик смен запретов пулов (directory/banned_now.rs): поставлен и снят — тоже смена.
    bans: u64,
    head: Option<u64>,
    coin: Address,
    usdt: Address,
    ticker: Option<String>,
    mids: Vec<Mid>,
    taxes: Vec<Option<CheckState<TokenTaxes>>>,
    builds: u64,
    published: Option<u64>,
    graph_ok: bool,
    paths: Vec<String>,
    shallow: u64,
    pools: Vec<Mark>,
}

impl Stamp {
    /// Что делает: отпечаток входов сейчас. Принимает: котировку, монету. Возвращает: None — память для монеты не
    /// действует (см. шапку). Только память, узел не спрашивается. Ошибок нет.
    pub fn take(q: &Quoting, coin: Address) -> Option<Stamp> {
        let (ctx, reg) = (&q.ctx, &q.reg);
        let usdt = q.tokens.usdt(ctx).ok()?;
        let usdt_dec = q.tokens.decimals_known(usdt)?;
        let settings = ctx.settings.generation();
        let mids = q.mids.active(ctx);
        let mut tokens = vec![coin, usdt];
        tokens.extend(mids.iter().map(|m| m.address));
        tokens.extend(ctx.addr("dex.native_wrapped").ok());
        let mut seen = std::collections::HashSet::new();
        tokens.retain(|t| seen.insert(*t));
        let mut pools = Vec::new();
        for (i, a) in tokens.iter().enumerate() {
            for b in &tokens[i + 1..] {
                for e in reg
                    .pair_arcs(*a, *b)
                    .into_iter()
                    .chain(reg.pair_arcs(*b, *a))
                {
                    pools.push(mark(q, &e)?);
                }
            }
        }
        let graph = reg.graph_cache();
        let paths = match route_cache::ttl(ctx).ok()? {
            Some(t) => graph.paths_of(usdt, coin, t),
            None => Vec::new(),
        };
        let graph_ok = !graph_read::active(ctx, reg)
            || graph_read::usable(ctx, reg, &q.tokens, usdt_dec)
                .is_ok_and(|l| l.reason().is_none());
        Some(Stamp {
            graph: Same(graph.bg().clone()),
            venue: ctx.place.id,
            account: ctx.account.clone(),
            wallet: ctx.wallet().ok(),
            exec: ctx.exec_info(),
            native: executor::native_capable(ctx),
            channels: channels::of(ctx)
                .filter_map(|c| ready::prepare(ctx, c).ok())
                .map(|r| (r.ch.id, r.method))
                .collect(),
            settings,
            bans: ctx.index.banned_now.changes(),
            head: q.heads.latest().map(|h| h.number),
            coin,
            usdt,
            ticker: q.tokens.ticker_of(coin),
            taxes: tokens
                .iter()
                .map(|t| q.checks.coin(t).map(|c| c.taxes))
                .collect(),
            mids,
            builds: graph.builds(),
            published: graph.bg().load().map(|s| s.seq),
            graph_ok,
            paths,
            shallow: reg.shallow_memo().seq(),
            pools,
        })
    }

    /// Номер головы отпечатка (вытеснение старых — book.rs). Ошибок нет.
    pub fn head(&self) -> Option<u64> {
        self.head
    }
}

/// Отметка пула; None — памяти нет (поколение 0 или цена от часов). Ошибок нет.
fn mark(q: &Quoting, e: &Entry) -> Option<Mark> {
    let ctx = &q.ctx;
    let r = &e.pool.reference;
    if e.state_gen == 0 || matches!(&e.pool.state, PoolState::Ekubo(d) if d.twamm.is_some()) {
        return None;
    }
    let facts = q.checks.pool_arc(r);
    let hook = e
        .pool
        .hooks
        .as_ref()
        .map(|h| h.address)
        .filter(|h| !h.is_zero());
    Some(Mark {
        pool: r.clone(),
        generation: e.state_gen,
        block: e.pool.block,
        valid: e.valid,
        asleep: e.asleep,
        family: std::ptr::from_ref(e.family) as usize,
        facts_fresh: facts_use::fresh(&facts).is_ok(),
        facts: Same(facts),
        deep: q.reg.depth().last(r).map(|d| (d.deep_buy, d.deep_sell)),
        hook: hook.and_then(|h| hook_code::get(ctx.place.id, h)),
        head: match &e.pool.state {
            PoolState::Ambient(s) => Some(s.stamp.current()),
            PoolState::FluidDexLite(s) => Some(s.stamp.current()),
            _ => None,
        },
        gates: [
            router_only::on(ctx.place.id, r),
            entry::fits_ok(ctx, e),
            v4_native_gate::allows(ctx, e, Gate::Ur),
            v4_native_gate::allows(ctx, e, Gate::Exec),
        ],
    })
}
