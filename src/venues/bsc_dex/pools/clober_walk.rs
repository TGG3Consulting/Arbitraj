//! Файл: venues/bsc_dex/pools/clober_walk.rs
//! Что делает: решение 585 ч. 4 (группа 1) — книга Clober V1 на блоке в PoolState::Levels, обычно за ОДИН шаг чтения:
//! уровни — getDepth(isBid, индекс) (OrderBook.sol L489-L494) и цена indexToPrice окном dex.load_batch индексов (asks —
//! вверх, bids — вниз). Окно ставится от лучших индексов прошлого чтения (фон), вместе с ним той же пачкой — лучшие
//! индексы и полная сторона книги getExpectedAmount (L179-L235). Сумма уровней не сошлась с полной стороной (книга глубже
//! окна или лучшая цена ушла) — ещё шаг, окно вдвое шире; книга прочитана целиком или ошибка.
//!
//! Кто вызывает: pools/book_events.rs (load). От чего зависит: clober_v1.rs (ABI, level), book_read.rs (many).
//! Настройки: dex.load_batch [DEX].
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, LevelBook, Rule};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::book_read::{self as br, bad};
use super::clober_v1::{NAME, abi::IClober, expected, level};
use super::families::Family;
use super::nami_batch as batch;

/// Лучшие индексы цены сторон (asks, bids) последнего чтения рынка: по ним первая пачка сразу просит окно уровней.
static HINT: LazyLock<Mutex<HashMap<(&'static str, Address), [i32; 2]>>> = LazyLock::new(Default::default);

/// Обход стороны книги: bids или asks, следующий индекс окна (None — ещё неизвестен), уровни (raw, цена), готово.
struct Walk {
    bid: bool,
    next: Option<i32>,
    got: Vec<(u64, U256)>,
    done: bool,
}

impl Walk {
    /// Индексы окна: asks — вверх, bids — вниз (порядок исполнения). Ошибок нет.
    fn span(&self, window: i32) -> Vec<u16> {
        let Some(from) = self.next.filter(|_| !self.done) else { return Vec::new() };
        (0..window).filter_map(|k| u16::try_from(if self.bid { from - k } else { from + k }).ok()).collect()
    }
}

/// Что делает: книга рынка `m` на блоке `at` (номер или «latest»; постоянное — `rule`). Шаг 1 — одной пачкой: полная
/// сторона getExpectedAmount обеих сторон, лучшие индексы и окно dex.load_batch индексов от прошлых лучших (HINT);
/// окно не накрыло книгу — следующий шаг, окно вдвое шире. Ошибки: NotApplicable (книга не сошлась), узел.
pub(super) async fn load(ctx: &Ctx, f: &Family, m: Address, tokens: [Address; 2], rule: Rule, at: &Value) -> GatewayResult<LevelBook> {
    let Rule::Clober { quote: q, quote_unit: qu, taker_fee, .. } = rule else { return Err(bad(ctx, NAME)) };
    let mut window = ctx.dex_int("dex.load_batch", f.id)?.clamp(1, u64::from(u16::MAX)) as i32;
    let key = (f.id, m);
    let hint = HINT.lock().unwrap_or_else(PoisonError::into_inner).get(&key).copied();
    // Начало окна — на четверть лучше прошлого индекса: лучшая цена могла сдвинуться внутрь спреда.
    let mut walks = [false, true].map(|bid| {
        let next = hint.map(|h| if bid { (h[1] + window / 4).min(i32::from(u16::MAX)) } else { (h[0] - window / 4).max(0) });
        Walk { bid, next, got: Vec::new(), done: false }
    });
    // asks целиком: bid | expendInput → (Σ raw·qu, …); bids: ask, !expendInput → (вход базы, Σ raw·qu − комиссия вверх).
    let (all_ask, all_bid) = (expected(u16::MAX, u64::MAX, U256::ZERO, 3), expected(0, u64::MAX / 2, U256::ZERO, 0));
    let mut full = [U256::ZERO; 2];
    let fee = U256::from(taker_fee);
    let net = |s: U256| s - (s * fee).div_ceil(U256::from(1_000_000u64));
    let mut first = true;
    while first || walks.iter().any(|w| !w.done) {
        let mut calls = Vec::new();
        if first {
            calls.extend([batch::view(at, m, all_ask.clone()), batch::view(at, m, all_bid.clone())]);
            calls.extend([false, true].map(|b| batch::view(at, m, IClober::bestPriceIndexCall { isBid: b })));
        }
        let spans = [walks[0].span(window), walks[1].span(window)];
        for (w, span) in walks.iter().zip(&spans) {
            for &i in span {
                calls.push(batch::view(at, m, IClober::getDepthCall { isBid: w.bid, priceIndex: i }));
                calls.push(batch::view(at, m, IClober::indexToPriceCall { priceIndex: i }));
            }
        }
        if calls.is_empty() {
            return Err(bad(ctx, NAME));
        }
        let mut rows = br::many(ctx, f, calls).await?.into_iter();
        let mut next = || rows.next().unwrap_or_else(|| Err(bad(ctx, NAME)));
        let mut best = [None; 2];
        if first {
            let (a, b) = (batch::decode(&next()?, all_ask.clone())?, batch::decode(&next()?, all_bid.clone())?);
            full = [a._0, b._1];
            let empty = [a._0.is_zero(), b._0.is_zero()];
            for (k, w) in walks.iter_mut().enumerate() {
                let row = next();
                w.done = empty[k];
                if !empty[k] {
                    best[k] = Some(i32::from(batch::decode(&row?, IClober::bestPriceIndexCall { isBid: w.bid })?));
                }
            }
        }
        for ((w, span), best) in walks.iter_mut().zip(&spans).zip(best) {
            for &i in span {
                let (d, p) = (next(), next());
                if w.done {
                    continue;
                }
                let raw = batch::decode(&d?, IClober::getDepthCall { isBid: w.bid, priceIndex: i })?;
                if raw > 0 {
                    w.got.push((raw, batch::decode(&p?, IClober::indexToPriceCall { priceIndex: i })?));
                }
            }
            if w.done {
                continue;
            }
            let sum = w.got.iter().fold(U256::ZERO, |s, (r, _)| s + U256::from(*r) * qu);
            w.done = !w.got.is_empty() && if w.bid { net(sum) == full[1] } else { sum == full[0] };
            let after = |i: u16| if w.bid { i32::from(i) - 1 } else { i32::from(i) + 1 };
            // Окно прошлого раза накрыло лучшую цену — дальше от его края; иначе — заново от лучшей.
            let kept = best.is_none_or(|b| span.iter().any(|&i| i32::from(i) == b));
            if !kept {
                w.got.clear();
                w.done = false;
            }
            w.next = if kept { span.last().map(|&i| after(i)) } else { best };
        }
        if let [Some(a), Some(b)] = best {
            HINT.lock().unwrap_or_else(PoisonError::into_inner).insert(key, [a, b]);
        }
        if !first {
            window = window.saturating_mul(2).min(i32::from(u16::MAX));
        }
        first = false;
    }
    // Вход котируемой берёт asks, вход базы — bids.
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    for w in walks {
        let side = w.got.into_iter().map(|l| level(&rule, !w.bid, l).ok_or_else(|| bad(ctx, NAME))).collect::<GatewayResult<_>>()?;
        sides[if w.bid { 1 - q } else { q }] = side;
    }
    Ok(LevelBook { market: m, tokens, sides, rule })
}
