//! Файл: tests/okx_pairs_770.rs
//! Что проверяет: решение 770 (критик П2.2, М1, М4) на записи справочника OKX tests/data/two_quotes_2026-12-29/okx_pairs.json:
//! - ставка комиссии пары — строка feeGroup с groupId пары из справочника; группы нет — общие taker, maker. Ответ trade-fee — по
//!   документации «Get fee rates» (живой ответ — только с ключами, до П9), ставки групп — параметр теста;
//! - шаг пары не разобран — правил у неё нет, а потерянный ордер по ней ищется: для поиска нужен только state.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::venues::okx.
use arb::core::types::{Cash, Pair};
use arb::gateway::by_pair::ByPair;
use arb::venues::okx::fees;
use arb::venues::okx::resolve::live;
use arb::venues::okx::symbols::Symbols;
use arb::venues::okx::symbols_parse::parse_list;
use rust_decimal::Decimal;
use serde_json::{Value, json};

fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

fn pairs() -> Value {
    let v: Value = serde_json::from_str(include_str!("data/two_quotes_2026-12-29/okx_pairs.json")).unwrap();
    v["data"].clone()
}

fn load(data: &Value) -> (Symbols, Vec<String>) {
    let (map, skipped) = parse_list(data, "USDC").unwrap();
    let mut all = ByPair::default();
    all.add(&usdc(), map);
    let s = Symbols::default();
    s.load_answer(all, data, chrono::Utc::now());
    (s, skipped)
}

#[test]
fn fee_is_of_the_group_of_the_pair() {
    let (s, _) = load(&pairs());
    let group = |inst: &str| s.fee_group(inst);
    assert_eq!((group("LINK-USDC").as_deref(), group("USDC-USDT").as_deref()), (Some("12"), Some("11")));
    let row = json!({
        "taker": "-0.001", "maker": "-0.0008", "takerUSDC": "", "makerUSDC": "",
        "feeGroup": [
            {"groupId": "11", "taker": "-0.0005", "maker": "0.0001"},
            {"groupId": "12", "taker": "-0.002", "maker": "-0.0015"},
        ],
    });
    let rate = |g: Option<&str>| {
        let r = fees::parse(&row, g).unwrap();
        (r.taker, r.maker, r.of_group)
    };
    let d = |n: i64| Decimal::new(n, 4);
    assert_eq!(rate(group("LINK-USDC").as_deref()), (d(20), d(15), true));
    assert_eq!(rate(group("USDC-USDT").as_deref()), (d(5), d(-1), true));
    assert_eq!(rate(Some("99")), (d(10), d(8), false), "группы нет в ответе — общая ставка");
    assert_eq!(rate(None), (d(10), d(8), false));
}

/// В ответе нет feeGroup, нет группы пары или её числа пусты — прежнее поле taker; в журнал о паре — один раз.
#[test]
fn answer_without_group_keeps_common_rate() {
    let old = json!({"taker": "-0.001", "maker": "-0.0008"});
    let other = json!({"taker": "-0.001", "maker": "-0.0008", "feeGroup": [{"groupId": "11", "taker": "-0.0005", "maker": "0"}]});
    let empty = json!({"taker": "-0.001", "maker": "-0.0008", "feeGroup": [{"groupId": "12", "taker": "", "maker": ""}]});
    for row in [old, other, empty] {
        let r = fees::parse(&row, Some("12")).unwrap();
        assert_eq!((r.taker, r.maker, r.of_group), (Decimal::new(10, 4), Decimal::new(8, 4), false), "{row}");
    }
    let f = fees::Fees::default();
    let round = ["LINK-USDT".to_string(), "LINK-USDC".to_string()];
    assert!(f.news(&round).is_some_and(|m| m.ends_with("LINK-USDT, LINK-USDC")));
    assert_eq!(f.news(&round), None);
    assert_eq!(f.news(&[]), None);
    // Ставка группы и общая разошлись: одна запись с обоими числами, только у пар к USDT; ставка — группы.
    let row = json!({"taker": "-0.001", "maker": "-0.0008", "feeGroup": [{"groupId": "12", "taker": "-0.002", "maker": "-0.0015"}]});
    let r = fees::parse(&row, Some("12")).unwrap();
    assert_eq!(f.apart("LINK-USDC", &r), None);
    let m = f.apart("LINK-USDT", &r).unwrap();
    assert!(m.contains("taker 0.002") && m.contains("общая — taker 0.001"), "{m}");
    assert_eq!(f.apart("SOL-USDT", &r), None);
    let same = json!({"taker": "-0.002", "maker": "-0.0015", "feeGroup": [{"groupId": "12", "taker": "-0.002", "maker": "-0.0015"}]});
    assert_eq!(fees::parse(&same, Some("12")).unwrap().common, None);
}

#[test]
fn lost_order_of_pair_with_bad_step_is_searched() {
    let mut data = pairs();
    let x = data.as_array_mut().unwrap().iter_mut().find(|x| x["instId"] == "LINK-USDC").unwrap();
    x["lotSz"] = json!("шаг");
    let (s, skipped) = load(&data);
    assert!(skipped.iter().any(|t| t.starts_with("LINK-USDC")), "{skipped:?}");
    let symbol = |ticker: &str| {
        let on = Pair::for_test_coin(ticker);
        s.symbol_of(&Pair::for_test(on.asset(), usdc()))
    };
    assert_eq!((symbol("SOL").as_deref(), symbol("LINK")), (Some("SOL-USDC"), None), "у LINK-USDC правил нет");
    assert_eq!(s.state_of("LINK-USDC").as_deref(), Some("live/normal"));
    assert!(live(&s, "LINK-USDC").is_ok());
    assert!(live(&s, "LINK-EUR").is_err());
}
