//! Файл: venues/bsc_dex/pools/registry_peer.rs
//! Что делает: решение 572 (этап 2 DEX ↔ DEX, 4.1.4а проекта, судьи З1, И1, Н19, К17) — засев реестра вселенной пулов
//! рыночным реестром площадки (`peer`), только чтение, без единого запроса к узлу:
//! - universe — реестр вселенной с peer = рыночный реестр (у рыночного peer = None — все методы побайтно прежние);
//! - чтение «свой, затем peer» (registry.rs get / entry / contains зовут сюда при промахе своего);
//! - snapshot_all — свой снимок ∪ снимок peer (свой выигрывает по PoolRef) — граф вселенной; snapshot — без изменений;
//! - version — своя + рыночная (обе только растут → сумма растёт, когда растёт любая);
//! - owner_of — реестр-владелец служебных полей пула (сверенность, отбор мелких, книга глубины): первая строка — ранний
//!   возврат при peer = None (Н19: у рынка ни замка, ни поиска);
//! - depth_r — глубина пула для графа: свой пул — прежний расчёт своей книгой; peer-пул — только peek книги рынка
//!   (И1: ни расчёта, ни записи слота, ни журнала, ни «пул готов»); нет готового слота на этом поколении — ребро
//!   пропускается до следующего поколения (рынок сам посчитает на своём пути). Решение 692: свежая запись вне реестра
//!   (поколение 0 — перечтение перед сделкой круга) считается отдельной книгой, без записи рынку;
//! - kept — retain вселенной не стирает таблицы процесса (prefetch_memo, fusion_book) пулов, которые есть у рынка (К17);
//! - follow — изменения рынка в фоновый граф вселенной: сравнивает состав и state_gen peer с памятью «пул → поколение»
//!   (её владелец — проход циклов вселенной) и ставит метки изменившихся, новых и ушедших peer-пулов в СВОЙ граф;
//!   возвращает их же — «изменившиеся пулы» для перебора.
//!
//! Вселенная peer не пишет: put / update / retain — только на своём реестре.
//! Кто вызывает: pools/registry.rs (get, entry, contains, version, retain), pools/graph.rs, pools/graph_eval.rs,
//! quote/select.rs, pools/depth_facts.rs (owner_of, depth_r), parts_universe.rs (universe), проход циклов вселенной
//! (follow; этап 5).
//! От чего зависит: pools/registry.rs, pools/depth_book.rs (peek), core/types (PoolRef).
//! Настройки: нет.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::depth_book::{Book, Depth};
use super::depth_key::Prep;
use super::registry::{Entry, Registry};

impl Registry {
    /// Реестр вселенной площадки `venue`, засеянный рыночным `peer` (None — экземпляр без бирж, засева нет).
    /// Ошибок нет.
    pub fn universe(venue: &'static str, peer: Option<Registry>) -> Self {
        Self {
            peer: peer.map(Arc::new),
            ..Self::for_venue(venue)
        }
    }

    /// Решение 693: реестр вселенной без рынка бирж — засев пуст. `market` — только чтобы retain вселенной не стёр таблицы
    /// процесса пулов рынка (К17): ни состояний, ни глубин его вселенная не читает. Ошибок нет.
    pub fn universe_alone(venue: &'static str, market: &Registry) -> Self {
        Self {
            keep: Some(Arc::new(market.clone())),
            ..Self::universe(venue, Some(Registry::for_venue(venue)))
        }
    }

    /// Рыночный реестр засева (только чтение). None — у рынка и в экземпляре без бирж. Ошибок нет.
    pub fn peer(&self) -> Option<&Registry> {
        self.peer.as_deref()
    }

    /// Владелец служебных полей пула `r` (Н19): у реестра без peer — он сам; иначе свой содержит пул — свой; peer
    /// содержит — peer; иначе свой. Ошибок нет.
    pub fn owner_of(&self, r: &PoolRef) -> &Registry {
        let Some(p) = self.peer.as_deref() else {
            return self;
        };
        if !self.read().contains(r) && p.contains(r) {
            p
        } else {
            self
        }
    }

    /// Пул из peer, а не свой (служебные поля — у рынка). Ошибок нет.
    pub fn is_peer(&self, r: &PoolRef) -> bool {
        !std::ptr::eq(self.owner_of(r), self)
    }

    /// Свой снимок ∪ снимок peer (свой выигрывает по PoolRef) — граф вселенной; без peer — snapshot. Ошибок нет.
    pub fn snapshot_all(&self) -> Vec<Arc<Entry>> {
        let mut own = self.snapshot();
        let Some(p) = self.peer.as_deref() else {
            return own;
        };
        let mine: HashSet<PoolRef> = own.iter().map(|e| e.pool.reference.clone()).collect();
        own.extend(
            p.snapshot()
                .into_iter()
                .filter(|e| !mine.contains(&e.pool.reference)),
        );
        own
    }

    /// Изменения рынка в свой фоновый граф (см. шапку). Принимает: память «пул → поколение» прошлого вызова (обновляется).
    /// Возвращает: пулы peer — изменившиеся, новые и ушедшие (метки уже поставлены). Без peer — пусто. Ошибок нет.
    pub fn follow(&self, seen: &mut HashMap<PoolRef, u64>) -> Vec<PoolRef> {
        let Some(p) = self.peer.as_deref() else {
            return Vec::new();
        };
        let now: HashMap<PoolRef, u64> = p
            .snapshot()
            .into_iter()
            .map(|e| (e.pool.reference.clone(), e.state_gen))
            .collect();
        let mut out: Vec<PoolRef> = now
            .iter()
            .filter(|(r, g)| seen.get(*r) != Some(*g))
            .map(|(r, _)| r.clone())
            .collect();
        out.extend(seen.keys().filter(|r| !now.contains_key(*r)).cloned());
        *seen = now;
        if !out.is_empty() {
            self.graph.bg().changes.mark_all(&out);
        }
        out
    }

    /// Решение 639: сколько СВОИХ пулов (без peer) — без копии списка. Ошибок нет.
    pub fn own_len(&self) -> usize {
        self.read().refs().len()
    }

    /// Решение 639: пулы набора `want`, которые есть в СВОЁМ реестре (как refs(), но цена — размер набора, а не реестра:
    /// у вселенной 124 тысячи пулов, отобранных — сотни). Ошибок нет.
    pub fn own_among(&self, want: &HashSet<PoolRef>) -> Vec<PoolRef> {
        let m = self.read();
        want.iter().filter(|r| m.contains(r)).cloned().collect()
    }

    /// Пулы `gone`, которых нет у peer (их таблицы процесса можно стирать — К17); без peer — те же, без копии.
    /// Ошибок нет.
    pub(super) fn kept_by_peer<'a>(&self, gone: &'a [PoolRef]) -> Cow<'a, [PoolRef]> {
        match self.keep.as_deref().or(self.peer.as_deref()) {
            None => Cow::Borrowed(gone),
            Some(p) => Cow::Owned(gone.iter().filter(|r| !p.contains(r)).cloned().collect()),
        }
    }

    /// Чтение при промахе своего: копия записи peer. Ошибок нет.
    pub(super) fn peer_get(&self, r: &PoolRef) -> Option<Entry> {
        self.peer.as_deref().and_then(|p| p.get(r))
    }

    /// Чтение при промахе своего: запись peer без копирования. Ошибок нет.
    pub(super) fn peer_entry(&self, r: &PoolRef) -> Option<Arc<Entry>> {
        self.peer.as_deref().and_then(|p| p.entry(r))
    }

    /// Есть ли пул у peer. Ошибок нет.
    pub(super) fn peer_contains(&self, r: &PoolRef) -> bool {
        self.peer.as_deref().is_some_and(|p| p.contains(r))
    }

    /// Версия peer (0 — нет). Ошибок нет.
    pub(super) fn peer_version(&self) -> u64 {
        self.peer.as_deref().map_or(0, |p| p.version())
    }
}

/// Глубина пула для графа (см. шапку). Принимает: как Book::depth_prep_r. Возвращает: глубину. Ошибки (текст): своего
/// пула и свежей записи peer-пула — как depth_prep_r; peer-пула из реестра — «глубина рыночного пула ещё не посчитана …».
#[allow(clippy::too_many_arguments)]
pub fn depth_r(
    reg: &Registry,
    ctx: &Ctx,
    tokens: &Tokens,
    e: &Entry,
    usdt_dec: u8,
    p: &Prep,
    recomputed: &mut bool,
) -> Result<Depth, String> {
    let owner = reg.owner_of(&e.pool.reference);
    if std::ptr::eq(owner, reg) {
        return reg
            .depth()
            .depth_prep_r(ctx, reg, tokens, e, usdt_dec, p, recomputed);
    }
    let r = &e.pool.reference;
    if let Some(d) = owner.depth().peek(r, e.state_gen) {
        return Ok(d);
    }
    // Решение 692: свежее состояние перед сделкой (load.rs renewed, поколение 0) в реестр не кладётся — в книге рынка его не
    // бывает никогда. Глубина считается отдельной книгой: прошлый вердикт — рыночный, рынку не пишется ничего.
    if e.state_gen == 0 {
        let book = Book::seeded(owner.depth().verdicts(std::iter::once(r)));
        return book.depth_prep_r(ctx, owner, tokens, e, usdt_dec, p, recomputed);
    }
    Err("глубина рыночного пула ещё не посчитана на этом состоянии".to_string())
}
