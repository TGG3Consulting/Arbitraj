//! Файл: venues/bsc_dex/pools/universe_bancor_tests.rs
//! Что делает: решение 620 (К27) — предотбор Bancor 2.1 на записи tests/data/qpause_581 (Ethereum, 31 конвертер: монеты резервов и
//! getConnectorBalance на одном блоке): вопросы — конвертеру, а не якорю; оценка — записанные резервы, у нативной монеты тоже;
//! чужая монета — откат контракта, пары нет. Мост и Rubicon во вселенную не идут; спящий конвертер будит LiquidityAdded.
//!
//! Кто вызывает: cargo test. От чего зависит: flate2. Моков нет: числа — запись.

use serde_json::Value;

use super::super::universe_store::SRC_TAIL;
use super::*;

const WETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";

#[test]
fn reserves_come_from_the_converter() {
    let raw = include_bytes!("../../../../tests/data/qpause_581/bancor_26664694.json.gz");
    let d: Value = serde_json::from_reader(flate2::read::GzDecoder::new(&raw[..])).unwrap();
    let wrapped: Address = WETH.parse().unwrap();
    let (mut n, mut native) = (0, 0);
    for (converter, c) in d["converters"].as_object().unwrap() {
        let held: Vec<(Address, U256)> = [0, 1]
            .map(|i| {
                let t = c["connectorTokens"][i].as_str().unwrap().parse().unwrap();
                (t, U256::from_str_radix(&c["balances"][i].to_string(), 10).unwrap())
            })
            .to_vec();
        let shown = |t: Address| if t == NATIVE { wrapped } else { t };
        let (token0, token1) = super::super::discover::sorted(shown(held[0].0), shown(held[1].0));
        let p = UniPool {
            family: "bancor".into(),
            address: converter.parse().unwrap(),
            token0,
            token1,
            source: SRC_TAIL.into(),
            block: 1,
            live: true,
            id: None,
            multi: false,
            cand: None,
        };
        let asks = calls(&p, wrapped);
        assert!(asks.iter().all(|x| x.0 == p.address), "спрашивается конвертер");
        // Ответ контракта: резерв своей монеты, на чужую — откат.
        let answer = |b: &Bytes| -> Answer {
            let t = ILegacy::getConnectorBalanceCall::abi_decode(b).unwrap().asset;
            let own = held.iter().find(|x| x.0 == t);
            own.map(|x| Bytes::from(x.1.to_be_bytes::<32>())).ok_or_else(|| "ERR_INVALID_RESERVE".into())
        };
        let answers: Vec<Answer> = asks.iter().map(|x| answer(&x.1)).collect();
        let of = |t: Address| held.iter().find(|x| shown(x.0) == t).unwrap().1;
        assert_eq!(amounts(&p, wrapped, &answers), Some((of(token0), of(token1))), "{converter}");
        assert_eq!(amounts(&p, wrapped, &[]), None);
        n += 1;
        native += usize::from(held.iter().any(|x| x.0 == NATIVE));
    }
    assert!(n == 31 && native > 0, "конвертеров {n}, с нативной монетой {native}");
}

#[test]
fn bridges_and_rubicon_stay_out() {
    assert!(unusable(Variant::BancorLegacy, true) && !unusable(Variant::BancorLegacy, false));
    assert!(unusable(Variant::RubiconClassic, true) && unusable(Variant::RubiconClassic, false));
    assert!(!unusable(Variant::BancorV3, true) && !unusable(Variant::RouterLedger, false));
}

#[test]
fn a_sleeping_converter_wakes_on_liquidity() {
    let f = families::make("bancor-legacy-wake", "bancor_legacy").unwrap();
    let added = alloy_primitives::keccak256("LiquidityAdded(address,address,uint256,uint256,uint256)");
    assert_eq!(super::super::universe_wake_topics::of(f), vec![added]);
}
