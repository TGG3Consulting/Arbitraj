//! Файл: venues/bsc_dex/pools/universe_attach.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.2 проекта) — подключение пулов вселенной, прошедших предотбор
//! (universe_screen.rs), к слушателям вселенной ТЕМИ ЖЕ функциями, что у рынка (переиспользование, не копия):
//! 1. пул рынка (есть в peer — засев, 4.1.4а) не подключается: каждый пул слушается один раз;
//! 2. проверка на своём узле — verify.rs (поля пула и реестр фабрики DEX; V4/Infinity — ключ у менеджера), кандидат
//!    «монета = token0, встречный = token1»; решение 640-б — встречный хаб (universe_sides.rs) (verify_rules::check сверяет пару без условия «встречный — USDT»);
//! 3. подключение — attach.rs (открытая пачка вида или новая со своим соединением; пулы ждут первого чтения в своём
//!    Loading вселенной, ядру не отдаётся); тикер токена вселенной — его адрес (символ ERC-20 не читается: лишний вызов);
//! 4. токены пулов — в Tokens вселенной (learn: известные не переименовываются), «новые пулы» — очередям проверок вселенной (Recheck::new_pools).
//!
//! Окружение — окружение служб (очередь служб, свой резервный узел): verify ходит к узлу через неё.
//! Кто вызывает: pools/universe_live.rs.
//! От чего зависит: ctx.rs, parts_universe.rs (Universe), pools/{verify, attach, created, discover, families,
//! universe_store, registry_peer}.rs.
//! Настройки: dex.verify_batch, dex.pools_per_sub, dex.factory, dex.pool_manager [DEX] (через verify и attach).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;

use crate::core::types::{Asset, PoolRef};
use crate::gateway::errors::GatewayResult;

use super::super::parts_universe::Universe;
use super::attach::{self, Late};
use super::created::Watch;
use super::discover::{Found, Scanned};
use super::families;
use super::listen::Pools;
use super::universe_sides;
use super::universe_store::UniPool;
use super::verify::{self, Candidate, Verdict};

/// Общее у подключений одного сеанса слушателей вселенной (как Watch рынка, без монет подписки). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Sink {
    pub known: Arc<Mutex<HashSet<PoolRef>>>,
    pub tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    pub late: Late,
    pub scanned: Scanned,
    /// Решение 707: какие пачки с каким видом DEX подключены (universe_rekind.rs).
    pub groups: super::universe_rekind::Groups,
}

/// Ссылка пула вселенной (как у реестра): у пары многотокенного пула — Multi, если у DEX dex.multi_pair = да (такую
/// строит проверка рынка — multi_pair::adopt), иначе Contract (этап 2в). Ошибок нет.
pub fn reference(ctx: &super::super::ctx::Ctx, p: &UniPool) -> PoolRef {
    let multi = p.multi && families::classify(ctx, &p.family).is_ok_and(|f| super::multi_pair::enabled(ctx, f));
    match (p.id, multi) {
        (Some(id), _) => PoolRef::Singleton { manager: p.address, id },
        // Этап 2г: строки общих контрактов хранят пару в порядке рынка «монета, встречный» (universe_pmm.rs) — ссылка, как
        // у проверки рынка (Found: token0 < token1).
        (None, true) => {
            let (t0, t1) = super::discover::sorted(p.token0, p.token1);
            PoolRef::Multi { contract: p.address, token0: t0, token1: t1 }
        }
        (None, false) => PoolRef::Contract(p.address),
    }
}

/// Кандидат проверки: DEX подключена (families::classify), пул — адрес или PoolId. None — DEX не подключена.
/// Ошибок нет.
pub fn candidate(ctx: &super::super::ctx::Ctx, p: &UniPool) -> Option<Candidate> {
    let family = families::classify(ctx, &p.family).ok()?;
    let pool = match (&p.cand, p.id) {
        (Some(c), _) => c.clone(),
        (None, Some(id)) => format!("{id}"),
        (None, None) => format!("{:#x}", p.address),
    };
    let (coin, quote) = universe_sides::of(ctx, family, (p.token0, p.token1)); // решение 640-б: встречный — хаб
    Some(Candidate { family, pool, coin, quote })
}

/// Подключает пулы `list` (см. шапку). Возвращает: (подключено, отклонено проверкой с примером причины).
/// Ошибки: NotConfigured (dex.verify_batch, dex.pools_per_sub), узел — кусок повторится в следующем проходе.
pub async fn attach(p: &Pools, u: &Universe, sink: &Sink, list: Vec<UniPool>) -> GatewayResult<(usize, Option<String>)> {
    let peer = u.reg.peer();
    // Решение 579, этап 3 (pg 4, суд В1): пул пары без хаба, впервые найденный проходом всех пар (не рынка), — «впервые
    // подключён этапом 3» (гейт глубины, quote/depth_gate.rs); остров, дошедший до подключения, — уже не остров (М2).
    for x in list.iter().filter(|x| x.source == super::universe_allpairs::SRC_PAIRS) {
        let r = reference(&p.ctx, x);
        if !peer.is_some_and(|m| m.contains(&r)) {
            super::super::quote::depth_gate::mark(p.ctx.place.id, r);
        }
    }
    super::universe_island::woke(p.ctx.place.id, u, &list);
    let cands: Vec<Candidate> = list
        .iter()
        .filter(|x| !peer.is_some_and(|m| m.contains(&reference(&p.ctx, x))))
        .filter(|x| !sink.known.lock().unwrap_or_else(|e| e.into_inner()).contains(&reference(&p.ctx, x)))
        .filter_map(|x| candidate(&p.ctx, x))
        .collect();
    if cands.is_empty() {
        return Ok((0, None));
    }
    let mut found: Vec<Found> = Vec::new();
    let mut why = None;
    for v in verify::verify(&p.ctx, &cands).await? {
        match v {
            Verdict::Taken(f) => found.push(*f),
            Verdict::Rejected(w) | Verdict::Failed(w) | Verdict::NotConnected(w) => why = why.or(Some(w)),
        }
    }
    universe_sides::flipped(u, &found);
    let tickers: HashMap<Address, String> = found
        .iter()
        .flat_map(|f| [f.token0, f.token1])
        .map(|a| (a, format!("{a:#x}")))
        .collect();
    let assets: Vec<Asset> = tickers
        .iter()
        .map(|(a, t)| Asset { chain: None, ticker: t.clone(), contract: Some(*a) })
        .collect();
    u.tokens.learn(&assets); // решение 638: известные токены (USDT, монеты рынка) имя не теряют
    let w = Watch {
        coins: tickers,
        usdt: Address::ZERO,
        scanned: sink.scanned.clone(),
        known: sink.known.clone(),
        tasks: sink.tasks.clone(),
        late: sink.late.clone(),
    };
    // Решение 707: по видам — смена вида одной DEX гасит только её пачки.
    let mut by: Vec<(&'static families::Family, Vec<Found>)> = Vec::new();
    for f in found {
        match by.iter_mut().find(|(k, _)| std::ptr::eq(*k, f.family)) {
            Some((_, l)) => l.push(f),
            None => by.push((f.family, vec![f])),
        }
    }
    let mut n = 0;
    for (family, list) in by {
        let from = sink.tasks.lock().unwrap_or_else(|e| e.into_inner()).len();
        n += attach::attach(p, &w, list, false).await?;
        super::universe_rekind::note(sink, family, from);
    }
    if n > 0 {
        u.wake.new_pools();
    }
    Ok((n, why))
}
