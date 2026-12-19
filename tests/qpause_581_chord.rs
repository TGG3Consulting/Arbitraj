//! Файл: tests/qpause_581_chord.rs
//! Что делает: решение 581, T2 — на записи бота Ethereum 8792 (tests/data/qpause_581/bancor_26664694.json.gz, H =
//! 26 664 694): сторона Bancor 2.1 без доказательства (exact = false) котируется хордой лесенки rateByPath
//! (quote::pool_quote::swap → quote/bancor21_quote.rs → pmm_ladder wallet_amounts): в точках — ответ сети, между точками
//! — НИЖЕ формулы контракта (math/bancor21.rs, она же rateByPath по T1): кривая выпуклая, хорда под ней. Это и была
//! причина пауз 19.12 «квотер > наш» (judge.md 12:00).
//! Общее доказательство этапа 2 (math/ladder_proof.rs proven, swapped) на той же записи совпадает с math/bancor21.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/native_common (окружение и запись пула), arb::venues::bsc_dex::{quote::pool_quote,
//! math::bancor21}, flate2.

mod native_common;

use alloy_primitives::{Address, U256};
use serde_json::Value;

use arb::core::types::bancor_legacy::BancorLegacyState;
use arb::core::types::{LadderPoint, PoolState};
use arb::venues::bsc_dex::math::bancor21::{Hop, input_for, out};
use arb::venues::bsc_dex::math::ladder_proof;
use arb::venues::bsc_dex::quote::pool_quote;
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

fn big(v: &Value) -> U256 {
    v.to_string().trim_matches('"').parse().unwrap()
}

#[tokio::test]
async fn t2_chord_is_below_formula_between_points() {
    let ctx = native_common::ctx("t581-chord").await;
    let raw = std::fs::read("tests/data/qpause_581/bancor_26664694.json.gz").unwrap();
    let d: Value = serde_json::from_reader(flate2::read::GzDecoder::new(&raw[..])).unwrap();
    let (mut wide, mut checked) = (0, 0);
    for p in d["paths"].as_array().unwrap() {
        if p["direction"].as_str().unwrap().contains("2^256") {
            continue;
        }
        let pool = p["pool"].as_str().unwrap().to_lowercase();
        let c = &d["converters"][&pool];
        let addr = |v: &Value| v.as_str().unwrap().parse::<Address>().unwrap();
        let toks = [addr(&c["connectorTokens"][0]), addr(&c["connectorTokens"][1])];
        let input = addr(&p["path"][0]);
        let i = toks.iter().position(|t| *t == input).unwrap();
        let hop = Hop { source: big(&c["balances"][i]), target: big(&c["balances"][1 - i]), fee_ppm: c["conversionFee"].as_u64().unwrap() as u32 };
        let mut pts: Vec<LadderPoint> = p["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| LadderPoint { amount_in: big(&q["in"]), amount_out: q["out"].as_str().unwrap().parse().unwrap() })
            .collect();
        pts.sort_by_key(|x| x.amount_in);
        let mut levels: [Vec<LadderPoint>; 2] = Default::default();
        levels[i] = pts.clone();
        let mut e = native_common::entry("bancor_legacy", None);
        (e.pool.token0, e.pool.token1) = (toks[0], toks[1]);
        e.pool.state = PoolState::BancorLegacy(Box::new(BancorLegacyState {
            second: None,
            anchor: addr(&c["anchor"]),
            converter: pool.parse().unwrap(),
            network: addr(&d["network"]),
            tokens: toks,
            reserves: toks,
            balances: [big(&c["balances"][0]), big(&c["balances"][1])],
            wallet_balances: [U256::ZERO; 2],
            fee_ppm: hop.fee_ppm,
            levels,
            exact: [false; 2],
        }));
        // Общее доказательство этапа 2 (math/ladder_proof.rs) на той же записи совпадает с Bancor (math/bancor21.rs).
        let f = |x: U256| out(&[hop], x);
        // Порог годной точки — допуск dex.quoter_max_diff_pct eth_dex записи 8792 (0,11).
        let min_out = min_units_for("0.11".parse().unwrap()).unwrap();
        assert!(ladder_proof::proven(&pts, min_out, f));
        let last = pts.last().unwrap().amount_in;
        for p in &pts {
            let want = input_for(&[hop], last, p.amount_out).unwrap();
            assert_eq!(ladder_proof::swapped(&pts, false, p.amount_out, f), Some((want, f(want).unwrap())));
        }
        let chord = |x: U256| pool_quote::swap(&ctx, &e, input, true, x).unwrap().amount_out;
        for w in pts.windows(2) {
            assert_eq!(chord(w[1].amount_in), w[1].amount_out);
            let x = (w[0].amount_in + w[1].amount_in) / U256::from(2u8);
            let (c, f) = (chord(x), out(&[hop], x).unwrap());
            // Узкий отрезок (x и x + 7): округление вниз обеих сторон — не больше 1 единицы выше формулы.
            assert!(c <= f + U256::ONE, "{pool} {x}: хорда {c} > формулы {f}");
            if w[1].amount_in - w[0].amount_in > U256::from(7u8) {
                assert!(c < f, "{pool} {x}: хорда {c} не ниже формулы {f}");
                wide += 1;
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 62 * 9);
    assert_eq!(wide, 62 * 4);
}
