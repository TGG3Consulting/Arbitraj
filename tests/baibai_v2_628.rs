//! Файл: tests/baibai_v2_628.rs
//! Что проверяет: решение 628 (T628-03) — BaiBai v2 на Base по записи сети (scripts/record_baibai_v2.py):
//! - реализации Entry и CurveBook не те, что в профиле: площадка закрыта, профиль не меняли;
//! - напрямую выплата равна котировке в обе стороны, а наш модуль отказывает уже с 0,01 WETH — смотрит остаток
//!   старого хранилища, откуда деньги ушли;
//! - надбавка за чаевые — по полям пары: порог, ставка, потолок;
//! - на записанных блоках цена BaiBai ни разу не лучше обычных пулов.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/data/baibai_2026-12-24/base.json, config/first_run_dex.json.

#[path = "common/first_run_profiles.rs"]
mod first_run_profiles;

use alloy_primitives::{U256, keccak256};
use serde_json::Value;

fn record() -> Value {
    serde_json::from_str(include_str!("data/baibai_2026-12-24/base.json")).unwrap()
}
fn n(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

#[test]
fn profile_still_names_the_previous_implementations() {
    let r = record();
    let p = &first_run_profiles::named(8453, "baibai").unwrap()["settings"];
    assert_ne!(p["dex.pool_implementation"], r["roles"]["entry"]["implementation"]);
    assert_ne!(p["dex.pmm_aux_implementations"][0], r["roles"]["book"]["implementation"]);
    assert_eq!(p["dex.pmm_aux_implementations"][1], r["roles"]["old_vault"]["implementation"]);
}

#[test]
fn direct_payout_is_exact_but_our_module_is_closed() {
    let r = record();
    let closed = format!("0x{}", hex::encode(&keccak256("ClosedMarket()".as_bytes())[..4]));
    let below = format!("0x{}", hex::encode(&keccak256("InsufficientOutput(uint256,uint256)".as_bytes())[..4]));
    let left = n(&r["old_vault_holds"]["usdc"]);
    for d in r["deals"].as_array().unwrap() {
        assert_eq!(d["paid_sell"], d["quote_sell"]);
        assert_eq!(d["paid_buy"], d["quote_buy"]);
        assert!(d["above"].as_str().unwrap().starts_with(&below));
        // Модуль сравнивает выход с остатком старого хранилища.
        if n(&d["quote_sell"]) > left {
            assert_eq!(d["module"]["error"], closed.as_str(), "{}", d["amount"]);
        } else {
            assert_eq!(d["module"]["status"], "0x1", "{}", d["amount"]);
        }
    }
    assert!(left < U256::from(2_000_000u64), "в старом хранилище меньше 2 USDC");
}

#[test]
fn tip_surcharge_follows_the_pair_fields() {
    let t = &record()["tip"];
    let k = |f: &str| U256::from(t[f].as_u64().unwrap());
    let mwei = U256::from(1_000_000u64);
    let floor = k("floor_mwei") * mwei;
    let rows = t["quotes"].as_array().unwrap();
    let gross = |q: &Value| n(&q["out"]) + n(&q["fee"]);
    for q in rows {
        assert_eq!(gross(q), gross(&rows[0]));
        let pips = (n(&q["tip_wei"]).saturating_sub(floor) * k("pips_per_mwei") / mwei).min(k("cap_pips"));
        // Прибавка комиссии — столько пипсов (1 / 1 000 000) от выхода до комиссии, с округлением до единицы.
        let want = gross(q) * pips / mwei;
        assert!((n(&q["fee"]) - n(&rows[0]["fee"])).abs_diff(want) <= U256::ONE, "{q}");
    }
}

#[test]
fn ordinary_pools_paid_more_on_every_recorded_block() {
    let r = record();
    let rows = r["against"].as_array().unwrap();
    assert_eq!(rows.len(), 40 * 3 * 2);
    for x in rows {
        assert!(n(&x["baibai"]) < n(&x["best_out"]), "{x}");
    }
}
