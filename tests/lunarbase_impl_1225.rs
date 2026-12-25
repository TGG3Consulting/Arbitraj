//! Файл: tests/lunarbase_impl_1225.rs (решение 663; сверка — по правилу решения 628).
//! Что проверяет: реализации LunarBase, сменившиеся 25.12.2026 (Base 0x9142f81f…, BSC 0x40462951…), по записям двух сетей:
//! прежние — те, что приняты решением 628; код отличается только адресом одной библиотеки, своим адресом и метаданными; настоящие
//! обмены прошли по котировке; цены до единицы как у прежней; обмен через модуль полный; кому отказ и с кого больше.
//! Профили Base и BSC и карточка PmmExecutor указывают на новые реализации.
//! Кто вызывает: cargo test. От чего зависит: tests/data/lunarbase_2026-12-24 и lunarbase_2026-12-25,
//! config/{pmm_bsc,first_run_dex}.json, ui/src/assets/pmm-bsc.json.

#[path = "common/first_run_profiles.rs"]
mod first_run_profiles;

use alloy_primitives::{U256, keccak256};
use serde_json::Value;

fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
fn records() -> [Value; 2] {
    [
        read(include_str!("data/lunarbase_2026-12-25/base.json")),
        read(include_str!("data/lunarbase_2026-12-25/bsc.json")),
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

#[test]
fn only_the_library_changed_since_the_accepted_code() {
    let accepted = [
        read(include_str!("data/lunarbase_2026-12-24/base.json")),
        read(include_str!("data/lunarbase_2026-12-24/bsc.json")),
    ];
    let code = read(include_str!("data/lunarbase_2026-12-25/code.json"));
    for ((r, was), net) in records().iter().zip(&accepted).zip(["base", "bsc"]) {
        assert_eq!(r["previous"], was["implementation"]);
        assert_eq!(r["previous_code"], was["implementation_code"]);
        assert_eq!(r["proxy_code"], was["proxy_code"]);
        let side = |k: &str, hash: &Value| {
            let c = &code[net][k];
            let raw = c["code"].as_str().unwrap().strip_prefix("0x").unwrap().to_owned();
            assert_eq!(format!("{:#x}", keccak256(hex::decode(&raw).unwrap())), hash.as_str().unwrap());
            // Хвост: 53 байта метаданных компилятора, из них 32 — хеш исходника.
            let body = raw[..raw.len() - 106].replace(&c["address"].as_str().unwrap()[2..], "SELF");
            let libraries = c["libraries"].as_array().unwrap();
            libraries.iter().fold(body, |b, l| b.replace(&l["address"].as_str().unwrap()[2..], "LIBRARY"))
        };
        let (new, old) = (side("new", &r["implementation_code"]["keccak256"]), side("old", &r["previous_code"]["keccak256"]));
        assert_eq!(new.matches("SELF").count(), 2);
        assert_eq!(new, old, "{net}");
        // Библиотек три, сменилась одна.
        let libraries = |k: &str| code[net][k]["libraries"].as_array().unwrap().clone();
        let (now, before) = (libraries("new"), libraries("old"));
        assert_eq!((now.len(), before.len()), (3, 3), "{net}");
        assert_eq!(now.iter().filter(|l| !before.contains(l)).count(), 1, "{net}");
    }
}

#[test]
fn real_swaps_after_the_change_were_paid_by_the_quote() {
    for (r, since) in records().iter().zip([75_039_356u64, 141_396_312]) {
        let k = n(&r["views"]["blacklistFeeMultiplier()"]);
        for side in [true, false] {
            let rows: Vec<_> = r["swaps"].as_array().unwrap().iter().filter(|s| s["x_to_y"] == side).collect();
            assert_eq!(rows.len(), 12, "{} {side}", r["chain_id"]);
            for s in rows {
                assert!(s["block"].as_u64().unwrap() > since);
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

/// Семь сочетаний чаевых и объёма: новая реализация отвечает как прежняя, выплата равна котировке, котировка 0 — откат.
#[test]
fn prices_and_tips_are_those_of_the_accepted_code() {
    for r in records() {
        let rows = r["same_state"].as_array().unwrap();
        assert_eq!(rows.len(), 7);
        for row in rows {
            assert_eq!(row["new"], row["old"], "{row}");
            for k in ["sell", "again", "buy"] {
                let x = &row["new"][k];
                if n(&x["quote"]).is_zero() {
                    assert!(x["paid"].is_null() && x["error"].is_string(), "{k} {row}");
                } else {
                    assert_eq!(n(&x["paid"]), n(&x["quote"]), "{k} {row}");
                }
            }
        }
    }
    let (now, was) = (
        read(include_str!("data/lunarbase_2026-12-25/tips.json")),
        read(include_str!("data/lunarbase_2026-12-24/tips.json")),
    );
    for net in ["base", "bsc"] {
        for k in ["slot", "word", "limit_wei", "slope"] {
            assert_eq!(now[net][k], was[net][k], "{net} {k}");
        }
    }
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
        assert_eq!(r["module"]["tipped"]["sell"]["error"], selector("InsufficientOutput()"));
        // Получатель в списке владельца: прежде откат, теперь обмен проходит ровно по котировке модуля.
        let b = &r["module"]["blacklist"];
        assert_eq!((n(&b["wallet_then"]["returnData"]), &b["stranger"]["status"]), (U256::ONE, &Value::from("0x0")));
        assert_eq!(b["sell"]["returnData"], b["quote"]["returnData"]);
        assert_eq!(n(&b["quote"]["returnData"]), n(&cases[0]["quote_sell"]));
    }
}

/// Что изменилось: списки отправителей и получателей больше не закрывают обмен, а дают комиссию с множителем — ту, что посторонний
/// платит и так; минимальный прокси EIP-1167 теперь закрыт и в BSC (в Base был). Кошелёк и модуль бота под это не подпадают.
#[test]
fn lists_cost_a_fee_and_minimal_proxies_are_refused() {
    let rules = read(include_str!("data/lunarbase_2026-12-25/rules.json"));
    let stale = selector("StalePrice()");
    for net in ["base", "bsc"] {
        let at = |case: &str, side: &str| rules[net]["cases"][case][side].clone();
        let plain = at("plain", "new");
        assert_eq!(plain, at("plain", "old"));
        assert_eq!(plain["quote"]["got"], plain["sell"]["got"]);
        for case in ["sender_listed", "recipient_listed"] {
            assert_eq!(at(case, "old")["sell"]["error"], stale, "{net} {case}");
            assert_eq!(at(case, "new"), plain, "{net} {case}");
        }
        for case in ["caller_delegated", "recipient_contract"] {
            assert_eq!((at(case, "new"), at(case, "old")), (plain.clone(), plain.clone()), "{net} {case}");
        }
        // Котировка получателя не видит: у вызывающего из списка доверенных она выше выплаты занесённому получателю.
        let (free, mixed) = (at("trusted", "new"), at("trusted_recipient_listed", "new"));
        assert!(n(&free["sell"]["got"]) > n(&plain["sell"]["got"]));
        assert_eq!((&mixed["quote"]["got"], &mixed["sell"]["got"]), (&free["quote"]["got"], &plain["sell"]["got"]));
        for case in ["caller_clone", "recipient_clone"] {
            assert_eq!(at(case, "new")["sell"]["error"], stale, "{net} {case}");
            assert_eq!(at(case, "old")["sell"]["error"].is_null(), net == "bsc", "{net} {case}");
        }
    }
}
