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
//! Пустые пулы V3 (нет ликвидности и тиков) в реестр сверки не кладутся; что отвечает верх с ними — печатается отдельно.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common (окружение), tests/upper_common, tests/cands_common.

mod cands_common;
mod route_common;
mod upper_common;

use arb::core::types::Side;
use arb::venues::bsc_dex::frozen_upper::line;
use cands_common::{load, put};
use rust_decimal::Decimal;
use upper_common::{ask, check_side};

#[tokio::test]
async fn recorded_candidates_quotes_never_beat_lines() {
    let (mut quotes, mut better, mut beaten) = (0, 0, vec![]);
    for net in std::fs::read_dir("tests/data/t159_cands").expect("запись") {
        let dirs = std::fs::read_dir(net.unwrap().path()).unwrap();
        let mut dirs: Vec<_> = dirs.map(|d| d.unwrap().path()).collect();
        dirs.sort();
        for dir in dirs {
            let c = load(&dir).await;
            let name = dir.display();
            println!(
                "{name}: пулов {}, пустых {}, не вошло {}",
                c.took,
                c.empty.len(),
                c.left
            );
            for side in [Side::Sell, Side::Buy] {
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
                beaten.extend(s.beaten.into_iter().map(|b| format!("{name}: {b}")));
            }
            for e in c.empty {
                put(&c.parts, e);
            }
            for side in [Side::Sell, Side::Buy] {
                let first = ask(None, Decimal::ONE, Decimal::ZERO);
                let l = line(&c.parts.quoting(), &c.pair.asset(), side, &first);
                println!("{name}: с пустыми пулами {side:?} — {:?}", l.err());
            }
        }
    }
    println!(
        "Т11 итого: котировок {quotes}, теснее ρ {better}, лучше прямой {}",
        beaten.len()
    );
    assert!(beaten.is_empty(), "котировки лучше прямой: {beaten:#?}");
    assert!(quotes > 100, "котировок мало: {quotes}");
}
