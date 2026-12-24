//! Файл: tests/t159_candidates_t11.rs
//! Что проверяет: Т11 (t159 рев.1) — прямые верха прибыли стороны DEX на ЗАПИСАННЫХ пулах 8 живых кандидатов Ethereum
//! 24.12.2026 (ZRO, GMEE, CHR, SAND, USDF, XCN, AGLD, AVA; блоки 26699344–26699394, у кандидата все пулы на одном
//! блоке): котировки бота не лучше ни одной прямой (tests/upper_common). Направление и вердикт кандидата не важны — тест
//! считает обе стороны сам. Биржевой стороны в записи нет: полный расчёт против верха — core_size_upper_602.rs,
//! core_size_cover_602.rs на стаканах tests/data.
//!
//! Запись — tests/data/t159_cands/<сеть>/<номер>/:
//! - pools.json.gz — {block, left, calls: {пул: {данные вызова: ответ}}}: пулы V2 и V3 «монета — валюта», «монета —
//!   промежуточная», «промежуточная — валюта» (маршрут до двух обменов); ответы slot0 и ticks — первые два слова. Ответы —
//!   сервера; слова и тики пулов с отрицательным тиком сервер прочитал не те (тик взят без знака) — они перечитаны на том
//!   же блоке публичным узлом, slot0 и liquidity совпали с записью. `left` — что не вошло и почему;
//! - input.json — вход без сумм владельца: coin, cash, mids, decimals, sizes (условная сетка), v2_fee_pips.
//!
//! Решение 632 (venues/bsc_dex/quote/bound_empty.rs), на тех же записях: первая прямая строится у всех 8 кандидатов в обе
//! стороны, хотя среди пулов есть пустые с ценой у края диапазона; пустой пул не отдаёт ничего ни при каком входе; тот же
//! пул с ликвидностью 1 (задаёт тест) не исключается — переполнение отключает верх, как раньше.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common (окружение), tests/upper_common, tests/cands_common.

mod cands_common;
mod route_common;
mod upper_common;

use alloy_primitives::U256;
use arb::core::types::{PoolState, Side};
use arb::venues::bsc_dex::frozen_upper::line;
use arb::venues::bsc_dex::quote::bound_empty::barren;
use arb::venues::bsc_dex::quote::pool_quote::swap;
use cands_common::{load, put};
use rust_decimal::Decimal;
use upper_common::{ask, check_side};

/// Папки кандидатов записи по порядку.
fn records() -> Vec<std::path::PathBuf> {
    let nets = std::fs::read_dir("tests/data/t159_cands").expect("запись");
    let mut v: Vec<_> = nets
        .flat_map(|n| std::fs::read_dir(n.unwrap().path()).unwrap())
        .map(|d| d.unwrap().path())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn recorded_candidates_quotes_never_beat_lines() {
    let (mut quotes, mut better, mut beaten, mut built) = (0, 0, vec![], [0, 0]);
    for dir in records() {
        let c = load(&dir).await;
        let name = dir.display();
        println!(
            "{name}: пулов {}, пустых {}, не вошло {}",
            c.took,
            c.empty.len(),
            c.left
        );
        for (i, side) in [Side::Sell, Side::Buy].into_iter().enumerate() {
            let s = check_side(&c.parts, c.pair, side, &c.sizes).await;
            println!(
                "{name}: {side:?} {:?}, котировок {}, теснее ρ {}, лучше прямой {}, прямых нет {:?}",
                s.kinds,
                s.quotes,
                s.better,
                s.beaten.len(),
                s.refused
            );
            quotes += s.quotes;
            better += s.better;
            // Виды пулов есть только у построенной первой прямой.
            built[i] += usize::from(!s.kinds.is_empty());
            beaten.extend(s.beaten.into_iter().map(|b| format!("{name}: {b}")));
        }
    }
    println!(
        "Т11 итого: котировок {quotes}, теснее ρ {better}, лучше прямой {}, верх строится: продажа {}, покупка {} из 8",
        beaten.len(),
        built[0],
        built[1]
    );
    assert!(beaten.is_empty(), "котировки лучше прямой: {beaten:#?}");
    assert_eq!(built, [8, 8], "верх строится не у всех");
    assert!(quotes > 100, "котировок мало: {quotes}");
}

#[tokio::test]
async fn empty_pools_give_nothing_and_live_ones_still_refuse() {
    for dir in records() {
        let c = load(&dir).await;
        let first = ask(None, Decimal::ONE, Decimal::ZERO);
        let buy = || line(&c.parts.quoting(), &c.pair.asset(), Side::Buy, &first);
        for e in &c.empty {
            for token in [e.pool.token0, e.pool.token1] {
                assert!(barren(e, token), "{:?}", e.pool.reference);
                for (exact_in, digits) in
                    [(true, 0), (true, 6), (true, 24), (false, 0), (false, 18)]
                {
                    let amount = U256::from(10u8).pow(U256::from(digits));
                    if let Ok(r) = swap(&c.parts.ctx, e, token, exact_in, amount) {
                        assert!(r.amount_out.is_zero() && !r.complete, "{r:?}");
                    }
                }
            }
        }
        assert!(buy().is_ok(), "{}: {:?}", dir.display(), buy().err());
        // Цена у края диапазона и ликвидность 1: пул не пуст — исключать нельзя.
        let mut edges = 0;
        for mut e in c.empty.clone() {
            let PoolState::V3 {
                liquidity, tick, ..
            } = &mut e.pool.state
            else {
                continue;
            };
            *liquidity = 1;
            if tick.abs() < 800_000 {
                continue;
            }
            assert!(!barren(&e, e.pool.token0) && !barren(&e, e.pool.token1));
            put(&c.parts, e);
            edges += 1;
        }
        assert!(edges > 0, "пулов у края диапазона нет");
        assert_eq!(
            buy().err().map(|w| w.0),
            Some("overflow"),
            "{}",
            dir.display()
        );
    }
}
