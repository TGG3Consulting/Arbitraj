//! Файл: venues/bsc_dex/pools/depth_rate.rs
//! Что делает: курс встречного токена X к расчётной монете для глубины пула (решения 52, 307, 410): пулы «X — расчётная» и их метки,
//! входящие в ключ глубины (depth_key.rs Prep). Решение 640-б — два вида курса:
//! - живой (live) — все пулы пары по реестру сейчас; у рынка — ровно как раньше: свой реестр, одна сторона пары. У вселенной при
//!   включённом курсе с шагом — свои пулы и рынка, пара в обе стороны (both);
//! - удержанный (rate_held.rs) — запись таблицы: метка — её поколение, пулы — копии на момент удержания.
//!
//! Кто вызывает: pools/{depth_key, rate_held, rate_turn}.rs, quote/{depth_band, rate_uni}.rs, check/source_uni.rs.
//! От чего зависит: pools/{registry, registry_peer}.rs, quote/{rate (мост через обёртку), rate_memo}.rs. Настройки: нет.

use std::collections::HashSet;
use std::sync::Arc;

use alloy_primitives::{Address, U256};

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::quote::rate;
use super::super::quote::rate_memo::Work;
use super::registry::{Entry, Registry};

/// Поколения пулов пары за `Arc` (решение 301 е2).
type Marks = Arc<Vec<u64>>;

/// Решение 307: пулы «встречный токен X — USDT» на одну подготовку — их поколения (часть ключа глубины) и сами записи
/// (по ним глубина переводится в USDT, quote/rate.rs best_in). Одно чтение реестра: поколения в ключе и пулы
/// в расчёте курса согласованы по построению. Дешёво клонируется.
/// Решение 410 (t195): записи — `Arc` реестра (pair_arcs), а не копии (by_pair): подготовка без пула в памяти (Book::depth
/// на каждый вызов deep_side без prep) копировала все записи пар «X — USDT» на КАЖДЫЙ вызов, даже при попадании в
/// память глубины. Подготовка живёт один расчёт (глубина одного пула, построение графа, котировка) — пока она держит
/// Arc, событие такого пула копирует запись в Registry::update (Arc::make_mut) не больше одного раза на пул; раньше копия
/// была всегда, на каждую подготовку.
#[derive(Clone)]
pub struct Rate {
    pub marks: Marks,
    pub pools: Arc<Vec<Arc<Entry>>>,
    pub bridge: Option<Arc<Bridge>>,
    /// Решение 640-б: удержанный курс — остальные пулы записи, кроме `pools` (лидеров). None — курс живой.
    pub rest: Option<Rest>,
}

/// Остальные пулы удержанной записи и наибольшие контрольные суммы, которые лидеры приняли: в X за расчётную монету и в расчётной за X.
/// Дешёво клонируется.
#[derive(Clone)]
pub struct Rest {
    pub pools: Arc<Vec<Arc<Entry>>>,
    pub sold: U256,
    pub paid: U256,
}

pub struct Bridge{
    pub wrapped:Address,
    pub to_wrapped:Vec<Arc<Entry>>,
    pub to_usdt:Vec<Arc<Entry>>,
}

impl Rate {
    /// Выход суммы `amount` токена `token` через лучший пул курса: у удержанного — лидеры, к остальным — только с суммой больше
    /// контрольной: меньшую лидеры не берут лишь потому, что она ничтожна, а таких пулов во вселенной половина. У живого — как раньше (rate_memo.rs best). Принимает ещё: память выходов (у удержанного она пуста — счётчик свопов), X (для текста).
    /// Ошибки: NoRoute.
    pub fn best(&self, ctx: &Ctx, memo: &mut Work, x: Address, token: Address, amount: U256) -> GatewayResult<U256> {
        let got = memo.best(ctx, &self.pools, x, token, amount);
        let Some(rest) = self.rest.as_ref().filter(|r| got.is_err() && amount > if token == x { r.sold } else { r.paid }) else {
            return got;
        };
        memo.best(ctx, &rest.pools, x, token, amount)
    }
}

/// Живой курс X (см. шапку). Принимает: реестр, X, расчётную монету, настройки моста (rate.rs bridge_settings), признак «вселенная с
/// курсом с шагом». Ошибок нет.
pub fn live(reg: &Registry, x: Address, usdt: Address, bridge: Option<&(Address, Vec<Address>)>, wide: bool) -> Rate {
    // Решение 410 (t195): Arc записей — без копии (см. Rate); порядок тот же, что у by_pair (индекс пары).
    let pools = if wide { both(reg, x, usdt) } else { reg.pair_arcs(x, usdt) };
    let mut v: Vec<u64> = pools.iter().map(|p| p.state_gen).collect();
    let bridge = bridge.filter(|b| bridged(b, x, usdt)).map(|(w, _)| {
        let to_wrapped = rate::bridge_pools(reg, x, *w);
        let to_usdt = rate::bridge_pools(reg, *w, usdt);
        v.extend(to_wrapped.iter().chain(&to_usdt).map(|e| e.state_gen));
        Arc::new(Bridge { wrapped: *w, to_wrapped, to_usdt })
    });
    v.sort_unstable();
    Rate { bridge, marks: Arc::new(v), pools: Arc::new(pools), rest: None }
}

/// Идёт ли курс X и через обёртку натива (dex.intermediate_wrapped_bridge). Ошибок нет.
pub fn bridged((w, allowed): &(Address, Vec<Address>), x: Address, usdt: Address) -> bool {
    *w != usdt && *w != x && allowed.contains(&x)
}

/// Пулы пары в обе стороны: свои и рынка (peer); пул есть у обоих — свой. Ошибок нет.
pub fn both(reg: &Registry, a: Address, b: Address) -> Vec<Arc<Entry>> {
    let mut out = rate::bridge_pools(reg, a, b);
    if let Some(m) = reg.peer() {
        let own: HashSet<PoolRef> = out.iter().map(|e| e.pool.reference.clone()).collect();
        out.extend(rate::bridge_pools(m, a, b).into_iter().filter(|e| !own.contains(&e.pool.reference)));
    }
    out
}
