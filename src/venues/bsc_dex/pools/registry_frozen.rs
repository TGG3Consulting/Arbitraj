//! Файл: venues/bsc_dex/pools/registry_frozen.rs
//! Что делает: решение 217 — снимок реестра пулов на момент решения о входе в сделку и замороженный реестр из него.
//! Снимок — только `Arc` записей (записи неизменяемы: запись реестра меняется через `Arc::make_mut`, которая копирует
//! запись, пока её держит снимок; карты тиков и бинов — так же). Дорогая часть (индексы) строится уже в фоновом
//! расчёте (frozen_from), путь сделки платит только за копию `Arc` нужных записей (десятки, одна короткая блокировка на
//! чтение) и вердиктов глубины этих пулов. Снимаются (исправления по проверке 217 — без полного реестра в любом режиме):
//! - пулы монеты (с USDT и с промежуточными монетами) и пулы «промежуточная — USDT» — как прямой режим;
//! - пулы «обёртка нативной монеты — расчётная монета» (dex.native_wrapped: WBNB, WETH): цена газа в расчётной монете
//!   при выборе маршрута (quote/pick.rs, route_gas.rs) — как у живой котировки, даже если обёртка не среди промежуточных;
//! - при dex.router_mode = graph — пулы путей, которые живой кэш графа уже нашёл для монеты (quote/route_cache.rs
//!   lookup); сами пути закрепляются в замороженном реестре (graph_cache.rs pinned) — граф заново не строится.
//!
//! Глубина пулов (решение 73) у замороженного реестра — своя книга, которая не пишет журнал и никого не будит, а
//! прошлый вердикт гистерезиса — копия из живой книги на момент снимка (depth_book.rs verdicts, seeded).
//! Решение 403: в снимок входит и опубликованный отбор мелких пулов живого реестра (quote/shallow_memo.rs) — замороженный
//! реестр допускает те же мелкие пулы, что живой на момент снимка.
//! Кто вызывает: venues/bsc_dex/frozen.rs.
//! От чего зависит: registry.rs, registry_index.rs, depth_book.rs, graph_cache.rs (Cache, Skeleton).
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::depth_book::{Book, Verdicts};
use super::graph::{Cache, PathsKey, Skeleton};
use super::registry::{Entry, Registry};
use super::registry_index::Pools;

/// Что снять для котировки монеты (см. шапку).
pub struct Want<'a> {
    pub coin: Address,
    /// Промежуточные монеты (решение 52).
    pub mids: &'a [Address],
    /// Встречный токен — расчётная монета площадки (USDT, USDC).
    pub usdt: Address,
    /// Обёртка нативной монеты (dex.native_wrapped: WBNB, WETH) — её пулы с расчётной монетой для цены газа; None — не
    /// задана.
    pub wbnb: Option<Address>,
    /// Скелеты путей графа монеты на этот момент (пусто — прямой режим или в кэше графа путей нет).
    pub paths: &'a [Skeleton],
}

/// Снимок: `Arc` записей (без повторов) и вердикты глубины этих пулов на момент снимка.
pub struct Snap {
    pub entries: Vec<Arc<Entry>>,
    pub verdicts: Verdicts,
    /// Решение 403: опубликованный снимок отбора мелких пулов живого реестра на момент снимка (quote/shallow_memo.rs).
    pub shallow: Arc<super::super::quote::shallow_memo::Snap>,
    /// Сверенные стороны пулов снимка на момент снимка (quoter_marks.rs — отбор рёбер графа).
    pub verified: super::quoter_marks::Marks,
}

impl Registry {
    /// Что делает: снимок записей для котировки монеты на этот момент (см. шапку).
    /// Принимает: что снять. Возвращает: снимок (без копирования самих записей). Ошибок нет.
    pub fn freeze(&self, w: &Want) -> Snap {
        self.freeze_for(w, None)
    }

    /// То же при продаже за валюту R (решение 770, w.usdt = R): `home` — расчётная монета площадки, её пулы с R, обёрткой и промежуточными нужны пути
    /// «монета — расчётная — R» и газу. None — обычный снимок. Ошибок нет.
    pub(in super::super) fn freeze_for(&self, w: &Want, home: Option<Address>) -> Snap {
        let mut seen: HashSet<PoolRef> = HashSet::new();
        let mut entries: Vec<Arc<Entry>> = Vec::new();
        {
            let m = self.inner.read().unwrap_or_else(|p| p.into_inner());
            let mut add = |e: &Arc<Entry>| {
                if seen.insert(e.pool.reference.clone()) {
                    entries.push(e.clone());
                }
            };
            m.coin(&w.coin).for_each(&mut add);
            for a in w.mids.iter().chain(w.wbnb.iter()) {
                m.pair(*a, w.usdt).for_each(&mut add);
            }
            if let Some(d) = home {
                m.pair(d, w.usdt).chain(m.pair(w.usdt, d)).for_each(&mut add);
                for a in w.mids.iter().chain(w.wbnb.iter()) {
                    m.pair(*a, d).chain(m.pair(w.usdt, *a)).for_each(&mut add);
                }
            }
            for (r, _, _) in w.paths.iter().flatten() {
                if let Some(e) = m.get(r) {
                    add(e);
                }
            }
        }
        // Блокировка реестра уже снята: вердикты — под своей короткой блокировкой книги глубины.
        let verdicts = self.depth.verdicts(seen.iter());
        // Сверенные стороны — значения на момент снимка (quoter_marks.rs), не общая карта живого реестра.
        let verified = self.verified.subset(seen.iter());
        Snap {
            entries,
            verdicts,
            verified,
            shallow: self.shallow.load(),
        }
    }

    /// Что делает: замороженный реестр из снимка: свои индексы, книга глубины с вердиктами момента снимка (без журнала
    /// и сигналов), кэш графа — с закреплённым набором путей монеты (если он был). Версия — 0 и не меняется.
    /// Принимает: снимок, закреплённые пути (ключ кэша и скелеты) или None. Возвращает: реестр. Ошибок нет.
    pub fn frozen_from(snap: &Snap, pinned: Option<(PathsKey, Arc<Vec<Skeleton>>)>) -> Registry {
        let pools = Pools::from_arcs(snap.entries.clone());
        Registry {
            venue: None,
            has_ambient: Arc::new(std::sync::atomic::AtomicBool::new(
                !pools.ambient_refs.is_empty(),
            )),
            has_market_paths: Arc::new(std::sync::atomic::AtomicBool::new(
                !pools.path_refs.is_empty(),
            )),
            inner: Arc::new(std::sync::RwLock::new(pools)),
            depth: Book::seeded(snap.verdicts.clone()),
            version: Arc::new(AtomicU64::new(0)),
            graph: pinned.map_or_else(Cache::default, |(k, v)| Cache::pinned(k, v)),
            // Решение 301 (е2): поколения снимка сохраняются; новые (если бы были записи) — после самого старшего.
            gens: Arc::new(AtomicU64::new(
                snap.entries.iter().map(|e| e.state_gen).max().unwrap_or(0),
            )),
            // Решение 339: у снимка отметок неудач нет (только для живого реестра, pool_fail.rs).
            fails: Default::default(),
            unread: Default::default(),
            // Решение 357: у снимка отметок «в обновлении» нет.
            holds: Default::default(),
            // Решение 382: у снимка доказательств нет.
            proofs: Default::default(),
            // Решение 403: у снимка — отбор мелких пулов живого реестра на момент снимка, без построителя
            // (решение 393: раньше — своя пустая память).
            shallow: super::super::quote::shallow_memo::Memo::fixed(snap.shallow.clone()),
            verified: snap.verified.clone(),
            // Решение 572: снимок котировки монеты рынка — без засева вселенной.
            peer: None,
            keep: None,
            // Решение 560: у снимка книга найденных комиссий пуста — комиссия едет в самих записях снимка.
            router_fees: Default::default(),
            // Решение 750: записи снимка не снимаются.
            left: Default::default(),
        }
    }
}
