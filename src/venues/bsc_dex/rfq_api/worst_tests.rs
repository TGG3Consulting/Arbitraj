//! В3: худшие суммы Swaap по guaranteed_price — на ценах примера ответа официальной документации (docs.swaap.xyz,
//! «/v1/rfq/quote»: expected_price 25500.31, guaranteed_price 25532.43) в обоих прочтениях цены.
use super::worst::{Quoted, bounds};
use alloy_primitives::U256;
use rust_decimal::Decimal;

fn doc() -> Quoted {
    Quoted { expected: "25500.31".parse().unwrap(), guaranteed: "25532.43".parse().unwrap() }
}
fn n(v: u64) -> U256 {
    U256::from(v)
}

#[test]
fn guaranteed_price_sets_the_worst_sums_in_either_reading() {
    let tolerance = Decimal::new(1, 3);
    // Цена — вход за единицу выхода: 25500.31 USDC (6) → 1 WBTC (8); хуже — больше входа за тот же выход.
    let sim = (n(25_500_310_000), n(100_000_000));
    let (spent, minimum) = bounds(doc(), tolerance, sim, (6, 8), false).unwrap();
    assert_eq!((spent, minimum), (sim.0, n(99_874_199)));
    let (debit, out) = bounds(doc(), tolerance, sim, (6, 8), true).unwrap();
    assert_eq!(out, sim.1);
    assert!((n(25_532_430_000)..=n(25_532_430_001)).contains(&debit), "{debit}");
    // Та же пара, но цена — выход за единицу входа: гарантированная лучше ожидаемой, предел контракта не понят (В10).
    let better = bounds(doc(), tolerance, (sim.1, sim.0), (8, 6), false).unwrap_err();
    assert!(better.contains("лучше expected_price"), "{better}");
    // Гарантированная хуже ожидаемой — те же числа в обратных ролях.
    let q = Quoted { expected: doc().guaranteed, guaranteed: doc().expected };
    let sell = bounds(q, tolerance, (sim.1, n(25_532_430_000)), (8, 6), false).unwrap();
    assert_eq!(sell, (sim.1, sim.0));
}

#[test]
fn unknown_reading_of_the_price_is_refused() {
    // Симуляция дала цену, далёкую от expected_price в обоих прочтениях.
    assert!(bounds(doc(), Decimal::new(1, 3), (n(1_000_000), n(1_000_000)), (6, 6), false).unwrap_err().contains("не сходится"));
}

#[test]
#[ignore = "нет записи: живой ответ Swaap /v1/rfq/quote с ключом (R5) — единица guaranteed_price (Г8)"]
fn recorded_reply_reads_the_price_in_one_way() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let dir = std::fs::read_dir(root).unwrap().filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.join("swaap.json").exists() && p.to_string_lossy().contains("arbitrum_rfq_api_"))
        .max().expect("нет записи arbitrum_rfq_api_*/swaap.json");
    let d: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("swaap.json")).unwrap()).unwrap();
    // Поля записи: response — ответ API; spent, net, di, dout — симуляция той же котировки.
    let price = |k: &str| d["response"][k].to_string().parse::<Decimal>().unwrap();
    let sum = |k: &str| d[k].as_str().unwrap().parse::<U256>().unwrap();
    let dec = |k: &str| d[k].as_u64().unwrap() as u8;
    let q = Quoted { expected: price("expected_price"), guaranteed: price("guaranteed_price") };
    let sim = (sum("spent"), sum("net"));
    let (spent, minimum) = bounds(q, Decimal::new(1, 2), sim, (dec("di"), dec("dout")), false).unwrap();
    assert!(spent == sim.0 && minimum <= sim.1 && !minimum.is_zero());
}
