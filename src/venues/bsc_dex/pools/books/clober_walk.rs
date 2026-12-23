//! Файл: venues/bsc_dex/pools/books/clober_walk.rs
//! Что делает: решение 585 ч. 4 (группа 1) — книга Clober V1 на блоке в PoolState::Levels за один шаг чтения (не больше
//! двух): одной пачкой — полная сторона getExpectedAmount (OrderBook.sol v1.1.0 L179-L235), лучшие индексы и окно
//! dex.load_batch индексов цены (getDepth L489-L494, indexToPrice; asks — вверх, bids — вниз) от лучших индексов прошлого
//! чтения. Лучшая цена ушла из окна — второй шаг: окно от неё; перед ордером (before_order.rs) — отказ LEFT без него.
//! Книга читается НЕ глубже окна: у старых рынков заявки разбросаны на тысячи индексов (факт 23.12.2026 — рынок v1.0.0
//! 0xc3c5…3ae0). Уровни за окном в расчёт не входят: сумма больше прочитанного — «не хватает», а не догадка.
//!
//! Кто вызывает: pools/books/load.rs (load). От чего зависит: clober_v1.rs (ABI), read.rs, quote/levels_fill.rs.
//! Настройки: dex.load_batch [площадка DEX].
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use alloy_primitives::{Address, Bytes, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, LevelBook, Rule};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::super::ctx::Ctx;
use super::read::{self as br, bad};
use super::super::super::quote::levels_fill::clober_level;
use super::clober_v1::{NAME, abi::IClober, expected};
use super::super::families::Family;
use super::super::nami_batch::{self as batch, Request};

/// Рынок: id DEX и адрес; лучшие индексы его сторон (asks, bids).
type Hints = HashMap<(&'static str, Address), [Option<i32>; 2]>;

/// Лучшие индексы цены сторон последнего чтения рынка: по ним первая пачка сразу просит окно уровней.
static HINT: LazyLock<Mutex<Hints>> = LazyLock::new(Default::default);

/// Индексы окна от `from` в порядке исполнения (bids — вниз, asks — вверх). Ошибок нет.
fn span(bid: bool, from: i32, window: i32) -> Vec<u16> {
    (0..window).filter_map(|k| u16::try_from(if bid { from - k } else { from + k }).ok()).collect()
}

/// Запросы уровня: глубина и цена каждого индекса окна. Ошибок нет.
fn asks(at: &Value, m: Address, bid: bool, indexes: &[u16]) -> Vec<Request> {
    let one = |&i: &u16| {
        let depth = batch::view(at, m, IClober::getDepthCall { isBid: bid, priceIndex: i });
        [depth, batch::view(at, m, IClober::indexToPriceCall { priceIndex: i })]
    };
    indexes.iter().flat_map(one).collect()
}

/// Уровни окна (raw, цена) из ответов asks: пустые индексы пропускаются. Ошибки: ответ не по ABI, узел.
fn levels(bid: bool, indexes: &[u16], rows: &mut Rows) -> GatewayResult<Vec<(u64, U256)>> {
    let mut got = Vec::new();
    for &i in indexes {
        let (depth, price) = (rows.take()?, rows.take());
        let raw = batch::decode(&depth, IClober::getDepthCall { isBid: bid, priceIndex: i })?;
        if raw > 0 {
            got.push((raw, batch::decode(&price?, IClober::indexToPriceCall { priceIndex: i })?));
        }
    }
    Ok(got)
}

/// Ответы пачки по порядку запросов.
struct Rows(std::vec::IntoIter<GatewayResult<Bytes>>);

impl Rows {
    /// Следующий ответ. Ошибки: откат вызова, ответов меньше, чем запросов.
    fn take(&mut self) -> GatewayResult<Bytes> {
        let none = || GatewayError::new(ErrorCode::BadResponse, None, "Clober V1: ответов пачки меньше, чем запросов");
        self.0.next().unwrap_or_else(|| Err(none()))
    }
}

/// Что делает: книга рынка `m` на блоке `at` (номер или «latest»; постоянное — `rule`), см. шапку. Ошибки:
/// NotApplicable — прочитанные уровни больше полной стороны книги; NoRoute — LEFT (before_order.rs); NotConfigured, узел.
pub(super) async fn load(ctx: &Ctx, f: &Family, m: Address, tokens: [Address; 2], rule: Rule, at: &Value) -> GatewayResult<LevelBook> {
    let Rule::Clober { quote: q, quote_unit, taker_fee, .. } = rule else { return Err(bad(ctx, NAME)) };
    let window = ctx.int("dex.load_batch")?.clamp(4, u64::from(u16::MAX)) as i32;
    let key = (f.id, m);
    let hint = HINT.lock().unwrap_or_else(PoisonError::into_inner).get(&key).copied().unwrap_or_default();
    // Окно — на четверть лучше прошлой лучшей цены: она могла сдвинуться внутрь спреда.
    let early = [false, true].map(|bid| {
        let from = hint[usize::from(bid)].map(|h| if bid { h + window / 4 } else { h - window / 4 });
        from.map_or_else(Vec::new, |i| span(bid, i, window))
    });
    // asks целиком: bid | expendInput → (Σ raw·unit, …); bids: ask, !expendInput → (вход базы, Σ raw·unit − комиссия вверх).
    let full = [expected(u16::MAX, u64::MAX, U256::ZERO, 3), expected(0, u64::MAX / 2, U256::ZERO, 0)];
    let mut calls: Vec<Request> = full.iter().map(|c| batch::view(at, m, c.clone())).collect();
    calls.extend([false, true].map(|bid| batch::view(at, m, IClober::bestPriceIndexCall { isBid: bid })));
    for (bid, w) in [false, true].into_iter().zip(&early) {
        calls.extend(asks(at, m, bid, w));
    }
    let mut rows = Rows(br::many(ctx, calls).await?.into_iter());
    let [ask, buy] = full;
    let (ask, buy) = (batch::decode(&rows.take()?, ask)?, batch::decode(&rows.take()?, buy)?);
    // Пустая сторона: лучший индекс пустой кучи контракт откатывает — ответ не нужен.
    let some = [!ask._0.is_zero(), !buy._0.is_zero()];
    let mut best = [None; 2];
    for (k, bid) in [false, true].into_iter().enumerate() {
        let row = rows.take();
        if some[k] {
            best[k] = Some(i32::from(batch::decode(&row?, IClober::bestPriceIndexCall { isBid: bid })?));
        }
    }
    let mut got: [Vec<(u64, U256)>; 2] = [levels(false, &early[0], &mut rows)?, levels(true, &early[1], &mut rows)?];
    {
        // Сторона опустела — остаётся её прошлая лучшая цена.
        let mut all = HINT.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = all.entry(key).or_default();
        for (s, b) in seen.iter_mut().zip(best) {
            *s = b.or(*s);
        }
    }
    // Лучшая цена вне окна (в фоне — и у самого его края) — второй шаг: окно от неё; перед ордером второго шага нет.
    let once = super::before_order::active();
    let near = window as usize / if once { 1 } else { 2 };
    let covered = |k: usize| best[k].is_none_or(|b| early[k].iter().take(near).any(|&i| i32::from(i) == b));
    if once && !(covered(0) && covered(1)) {
        return Err(ctx.err(ErrorCode::NoRoute, format!("{NAME}: {}", super::before_order::LEFT)));
    }
    let late = [0, 1].map(|k| if covered(k) { Vec::new() } else { best[k].map_or_else(Vec::new, |b| span(k == 1, b, window)) });
    if late.iter().any(|w| !w.is_empty()) {
        let calls = [asks(at, m, false, &late[0]), asks(at, m, true, &late[1])].concat();
        let mut rows = Rows(br::many(ctx, calls).await?.into_iter());
        for (k, w) in late.iter().enumerate().filter(|(_, w)| !w.is_empty()) {
            got[k] = levels(k == 1, w, &mut rows)?;
        }
    }
    let cash = |k: usize| got[k].iter().fold(U256::ZERO, |s, (raw, _)| s + U256::from(*raw) * quote_unit);
    let sold = cash(1);
    let net = sold - (sold * U256::from(taker_fee)).div_ceil(U256::from(1_000_000u64));
    if cash(0) > ask._0 || net > buy._1 {
        return Err(bad(ctx, NAME));
    }
    // Вход котируемой берёт asks, вход базы — bids.
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    for (k, list) in got.into_iter().enumerate() {
        let side = list.into_iter().map(|(raw, price)| clober_level(&rule, k == 0, raw, price).ok_or_else(|| bad(ctx, NAME))).collect::<GatewayResult<_>>()?;
        sides[if k == 0 { q } else { 1 - q }] = side;
    }
    Ok(LevelBook { market: m, tokens, sides, rule })
}
