//! Файл: tests/lunarbase_impl_628.rs (решение 628).
//! Что проверяет: реализации LunarBase, сменившиеся к 24.12.2026 (Base 0x10fb1fb9…, BSC 0x2758d494…), по записям двух
//! сетей (scripts/record_lunarbase_impl.py): профили и карточка указывают на них; настоящие обмены обеих сторон прошли по
//! котировке; котировка равна выплате, а нулевая котировка — откату; надбавка за чаевые выше порога — как у прежней
//! реализации; обмен через PmmExecutor полный, отказы ожидаемые; чёрный список получателей даёт откат, а не недоплату.
//! Кто вызывает: cargo test. От чего зависит: tests/data/lunarbase_2026-12-24, config/{pmm_bsc,first_run_dex}.json.

#[path = "common/first_run_profiles.rs"]
mod first_run_profiles;

use alloy_primitives::{U256, keccak256};
use serde_json::Value;

fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
fn records() -> [Value; 2] {
    [
        read(include_str!("data/lunarbase_2026-12-24/base.json")),
        read(include_str!("data/lunarbase_2026-12-24/bsc.json")),
    ]
}
/// Число: десятичная строка или слово ABI.
fn n(v: &Value) -> U256 {
    let s = v.as_str().unwrap();
    s.strip_prefix("0x").map_or_else(|| s.parse().unwrap(), |h| U256::from_str_radix(h, 16).unwrap())
}
fn selector(name: &str) -> String {
    format!("0x{}", hex::encode(&keccak256(name.as_bytes())[..4]))
}

#[test]
fn profiles_and_card_follow_the_recorded_implementation() {
    let [base, bsc] = records();
    let cfg = read(include_str!("../config/pmm_bsc.json"));
    let card = read(include_str!("../ui/src/assets/pmm-bsc.json"));
    let first = &first_run_profiles::named(8453, "lunarbase").unwrap()["settings"];
    for (r, p) in [(&base, first), (&bsc, &cfg["profiles"]["lunarbase-bsc"])] {
        assert_eq!(p["dex.pmm_pool"], r["pool"]);
        assert_eq!(p["dex.pool_implementation"], r["implementation"]);
        assert_eq!(p["dex.pmm_runtime_hashes"][0], r["proxy_code"]["keccak256"]);
        assert_eq!(p["dex.pmm_runtime_hashes"][1], r["implementation_code"]["keccak256"]);
        assert!(p["dex.module_runtime_hashes"].as_array().unwrap().contains(&r["module"]["runtime_keccak"]));
        // Порядок монет прежний: X — нативная, Y — встречная; пул открыт.
        assert_eq!(n(&r["views"]["X()"]), U256::ZERO);
        assert_eq!(n(&r["views"]["Y()"]), n(&p["dex.pmm_counter"]));
        assert_eq!((n(&r["views"]["isFresh()"]), n(&r["views"]["paused()"])), (U256::ONE, U256::ZERO));
    }
    assert_eq!(card["lunarProxyHash"], bsc["proxy_code"]["keccak256"]);
    assert_eq!(card["lunarImplementation"], bsc["implementation"]);
    assert_eq!(card["lunarImplementationHash"], bsc["implementation_code"]["keccak256"]);
}

/// Настоящие обмены: выплата — котировка участника на состоянии до обмена; вызывающий не виден — котировка постороннего
/// равна dy + fee − множитель × fee с округлением не больше множителя.
#[test]
fn real_swaps_were_paid_by_the_quote() {
    for r in records() {
        let k = n(&r["views"]["blacklistFeeMultiplier()"]);
        for side in [true, false] {
            let rows: Vec<_> = r["swaps"].as_array().unwrap().iter().filter(|s| s["x_to_y"] == side).collect();
            assert!(rows.len() >= 10, "{} {side}", r["chain_id"]);
            for s in rows {
                assert!(n(&s["outsider_quote"]) <= n(&s["amount_out"]), "{}", s["tx"]);
                if s["by"] == "caller" {
                    assert!(s["caller"].is_string());
                    continue;
                }
                assert_eq!(s["by"], "outsider");
                let want = n(&s["amount_out"]) + n(&s["fee"]) - k * n(&s["fee"]);
                assert!(want.abs_diff(n(&s["outsider_quote"])) <= k, "{}", s["tx"]);
            }
        }
    }
}

/// Одно состояние, чаевые от нуля до запретных: выплата равна котировке, котировка 0 — откат. До порога (Base 8 700 000
/// wei, BSC 0,1 gwei) чаевые цену не меняют, выше — хуже; у прежней реализации числа те же.
#[test]
fn quote_equals_payout_and_tips_above_the_threshold_cost() {
    for (r, limit) in records().iter().zip([8_700_000u64, 100_000_000]) {
        let rows = r["same_state"].as_array().unwrap();
        let free = n(&rows[0]["new"]["sell"]["quote"]);
        for row in rows {
            for k in ["sell", "again", "buy"] {
                let x = &row["new"][k];
                if n(&x["quote"]).is_zero() {
                    assert!(x["paid"].is_null() && x["error"].is_string(), "{k} {row}");
                } else {
                    assert_eq!(n(&x["paid"]), n(&x["quote"]), "{k} {row}");
                }
            }
            for k in ["sell", "buy"] {
                assert_eq!(row["new"][k], row["old"][k], "{k}");
            }
            if row["amount"] == rows[0]["amount"] {
                let sold = n(&row["new"]["sell"]["quote"]);
                assert_eq!(sold < free, n(&row["tip_wei"]) > U256::from(limit), "{row}");
            }
        }
    }
}

/// Что изменилось: Base — после крупного обмена второй того же отправителя в том же блоке не котируется (в BSC так было);
/// BSC — выплата на чужой обычный кошелёк откатывается.
#[test]
fn what_the_new_implementation_changed() {
    let [base, bsc] = records();
    let large = |r: &Value| r["same_state"].as_array().unwrap().last().unwrap().clone();
    let (b, s) = (large(&base), large(&bsc));
    assert_eq!(n(&b["new"]["again"]["quote"]), U256::ZERO);
    assert!(!n(&b["old"]["again"]["quote"]).is_zero());
    assert_eq!(s["new"]["again"], s["old"]["again"]);
    assert_eq!(n(&s["new"]["again"]["quote"]), U256::ZERO);
    assert!(b["new"]["third"].is_null() && s["old"]["third"].is_null());
    assert_eq!(s["new"]["third"], "0xafe92b67");
}

#[test]
fn module_round_trip_is_exact_and_refusals_are_expected() {
    let unit = U256::from(10u64).pow(U256::from(18u8));
    for r in records() {
        let cases = r["module"]["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 2);
        for c in cases {
            let x = |k: &str| n(&c["results"][k]["returnData"]);
            let (amount, sell, buy) = (n(&c["amount"]), n(&c["quote_sell"]), n(&c["quote_buy"]));
            assert_eq!((x("sell"), x("sold_out"), x("sold_in")), (sell, sell, unit - amount));
            assert_eq!((x("buy"), x("bought_in"), x("bought_out")), (buy, U256::ZERO, unit - amount + buy));
            for k in ["module_wrapped", "module_counter", "allow_wrapped", "allow_counter"] {
                assert_eq!(x(k), U256::ZERO, "{k}");
            }
            for (k, e) in [
                ("wrong_market", "InvalidOrder()"),
                ("wrong_token", "UnsupportedToken()"),
                ("expired", "InvalidOrder()"),
                ("above", "InsufficientOutput()"),
                ("repeat", "UnsupportedToken()"),
            ] {
                assert_eq!(c["results"][k]["error"], selector(e), "{k}");
            }
        }
        // Чаевые выше порога: минимум взят по котировке без них — модуль откатывает, меньше минимума не приходит.
        assert_eq!(r["module"]["tipped"]["sell"]["error"], selector("InsufficientOutput()"));
    }
}

/// Новое право владельца пула. Сейчас ни кошелёк, ни модуль записи в списке не стоят; занесённому получателю котировка
/// прежняя, а обмен откатывается под видом устаревшей цены.
#[test]
fn recipient_blacklist_reverts_without_underpaying() {
    for r in records() {
        let b = &r["module"]["blacklist"];
        for k in ["wallet_now", "module_now"] {
            assert_eq!(n(&b[k]["returnData"]), U256::ZERO, "{k}");
        }
        assert_eq!(b["stranger"]["status"], "0x0", "список ставит только владелец");
        assert_eq!(n(&b["wallet_then"]["returnData"]), U256::ONE);
        assert_eq!(n(&b["quote"]["returnData"]), n(&r["module"]["cases"][0]["quote_sell"]));
        assert_eq!(b["sell"]["error"], selector("StalePrice()"));
    }
}
