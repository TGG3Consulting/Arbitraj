//! Файл: venues/bsc_dex/pools/graph_top.rs
//! Что делает: решение 509 (п. 2) — отбор рёбер пары токенов в граф маршрутов ПО КАЖДОЙ СТОРОНЕ отдельно. Раньше топ
//! пары (dex.route_max_pools_per_edge) шёл по рангу max(глубина покупки, продажи) — пул, пустой по одной стороне
//! (например CL-пул с ликвидностью только по одну сторону цены, пустой выход), занимал место пары за счёт другой
//! стороны и вытеснял пул, рабочий по этой стороне. Теперь:
//! - сторона пула «годна», если она глубокая (вердикт книги глубины с гистерезисом — решение 73) или пул допущен как
//!   мелкий (решение 393, снимок отбора) и глубина стороны в полосе больше нуля; пустая сторона (глубина 0) места не
//!   занимает ни при каком семействе;
//! - по каждой стороне — до K пулов (K = dex.route_max_pools_per_edge) в порядке: глубина стороны, сверенная с квотером
//!   (pools/quoter_marks.rs), затем глубина стороны, затем ранг пула, затем ключ ничьей; в граф — объединение двух
//!   списков (пул в обоих — одно ребро), т. е. до 2·K рёбер на пару; на практике обычно K (одни и те же пулы).
//! - Порядок объединения — порядок прежнего топа (допущенная глубина, ранг, ключ) — детерминирован.
//! - Решение 583 (F): сторона с итогом сверки «не прошла» или на паузе (бит fail, quoter_marks.rs) и обе стороны пула
//!   Uniswap V4 с нативной монетой (v4_native.rs) не годны: select их отверг бы, места пары они не занимают.
//!
//! Пул, ставший непустым, попадает в граф на ближайшем круге владельца графа: событие пула → запись реестра → отметка
//! изменённого пула (graph_changes.rs) → пересчёт глубины на новом состоянии (вход в «глубокий» без гистерезиса) →
//! этот отбор. Таймеров нет.
//! Кто вызывает: pools/graph.rs (build_measured), pools/graph_work.rs (refresh).
//! От чего зависит: pools/depth_book.rs (Depth), pools/quoter_marks.rs (bit), rust_decimal.
//! Настройки: нет (K даёт вызывающий).

use rust_decimal::Decimal;

/// Оценка одной стороны пула для отбора.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SideScore {
    /// Сторона годна для графа (см. шапку).
    pub ok: bool,
    /// Глубина стороны в полосе, если сторона сверена с квотером, иначе 0.
    pub usable: Decimal,
    /// Глубина стороны в полосе.
    pub band: Decimal,
}

impl SideScore {
    /// Оценка стороны. Принимает: глубокая ли сторона, допущен ли пул как мелкий, сверена ли сторона, отказана ли она
    /// (решение 583: итог сверки «не прошла» или пауза — бит fail quoter_marks.rs; нативный V4 — v4_native.rs), глубину в
    /// полосе. Возвращает: оценку. Ошибок нет.
    pub fn new(deep: bool, shallow_ok: bool, verified: bool, fail: bool, band: Decimal) -> SideScore {
        SideScore {
            // Решение 583 (F): отказанная сторона места пары не занимает — select её отверг бы (итог сверки Err или
            // пауза; нативный V4 без исполнения, Б5); сверка идёт по всему реестру (quoter_cycle.rs) — сторона вернётся.
            ok: (deep || (shallow_ok && band > Decimal::ZERO)) && !fail,
            usable: if verified { band } else { Decimal::ZERO },
            band,
        }
    }
}

/// Оценки сторон пула [покупка, продажа] по глубине книги (вердикты deep_* — с гистерезисом), допуску мелкого пула
/// (решение 393), отметке сверки с квотером (quoter_marks.rs bit, fail) и отказу нативного V4 (`native`, решение 583:
/// CEX ↔ DEX не получает путь графа через пул без исполнения). Ошибок нет.
pub fn sides(d: &super::depth_book::Depth, shallow_ok: bool, mask: u8, native: bool) -> [SideScore; 2] {
    use super::quoter_marks::{bit, fail};
    use crate::core::types::Side;
    let side = |s: Side, deep: bool, band: Decimal| {
        let failed = native || mask & fail(s) != 0;
        SideScore::new(deep, shallow_ok, mask & bit(s) != 0, failed, band)
    };
    [
        side(Side::Buy, d.deep_buy, d.band.buy),
        side(Side::Sell, d.deep_sell, d.band.sell),
    ]
}

/// Кандидат пары: оценки сторон [покупка, продажа], ранг пула, ключ ничьей и сам элемент.
pub struct Cand<T> {
    pub sides: [SideScore; 2],
    pub rank: Decimal,
    pub tie: String,
    pub item: T,
}

impl<T> Cand<T> {
    /// Хоть одна сторона годна. Ошибок нет.
    pub fn any(&self) -> bool {
        self.sides[0].ok || self.sides[1].ok
    }

    /// Допущенная глубина пула (как quoter_marks::usable): наибольшая сверенная глубина годных сторон. Ошибок нет.
    pub fn usable(&self) -> Decimal {
        self.sides
            .iter()
            .filter(|s| s.ok)
            .map(|s| s.usable)
            .max()
            .unwrap_or_default()
    }
}

/// Отбор рёбер пары (см. шапку). Принимает: кандидатов, K > 0. Возвращает: оставленные элементы. Ошибок нет.
pub fn pick<T>(mut list: Vec<Cand<T>>, k: usize) -> Vec<T> {
    list.retain(Cand::any);
    // Порядок объединения — прежний порядок топа.
    list.sort_by(|x, y| {
        y.usable()
            .cmp(&x.usable())
            .then_with(|| y.rank.cmp(&x.rank))
            .then_with(|| x.tie.cmp(&y.tie))
    });
    let mut keep = vec![false; list.len()];
    for side in 0..2 {
        let mut idx: Vec<usize> = (0..list.len()).filter(|&i| list[i].sides[side].ok).collect();
        idx.sort_by(|&a, &b| {
            let (x, y) = (&list[a], &list[b]);
            y.sides[side]
                .usable
                .cmp(&x.sides[side].usable)
                .then_with(|| y.sides[side].band.cmp(&x.sides[side].band))
                .then_with(|| y.rank.cmp(&x.rank))
                .then_with(|| x.tie.cmp(&y.tie))
        });
        for i in idx.into_iter().take(k) {
            keep[i] = true;
        }
    }
    list.into_iter()
        .zip(keep)
        .filter_map(|(c, kp)| kp.then_some(c.item))
        .collect()
}
