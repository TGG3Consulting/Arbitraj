//! Файл: tests/bsc_pmm_executor.rs (решение 511).
//! Что делает: проверяет на записанных данных BSC профили ElfomoFi / LunarBase (config/pmm_bsc.json), карточку CREATE
//! PmmExecutor (ui/src/assets/pmm-bsc.json) и запись исполнения модуля на живом блоке BSC
//! (tests/data/bsc_pmm_2026-12-07/pmm_executor_bsc.json — scripts/record_pmm_executor_bsc.py в GitHub Actions):
//! реестр пар роутера, хеш кода, совпадение runtime и привязок, полные дельты кошелька, чистый модуль и отказы.
//! Кто вызывает: cargo test. От чего зависит: записанные файлы выше, elfomo::listed, sha2, alloy-primitives.
use alloy_primitives::{Address, U256, keccak256};
use arb::venues::bsc_dex::pools::elfomo;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
fn config() -> Value {
    read(include_str!("../config/pmm_bsc.json"))
}
fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}
fn word(v: &Value) -> U256 {
    let hex = v.as_str().unwrap().trim_start_matches("0x");
    U256::from_str_radix(if hex.is_empty() { "0" } else { hex }, 16).unwrap()
}

/// Реестр getSupportedPairs роутера BSC (узел Тиграна, блок 138008534): 14 пар, у всех встречная — USDT; профиль
/// elfomofi-bsc перечисляет ровно эти монеты, код роутера совпадает с хешем профиля.
#[test]
fn elfomo_profile_matches_recorded_registry_and_code() {
    let rec = read(include_str!("data/bsc_pmm_2026-12-07/chaincheck_bsc.json"));
    let p = &config()["profiles"]["elfomofi-bsc"];
    let raw = hex::decode(rec["elfomo"]["getSupportedPairs_raw"].as_str().unwrap().trim_start_matches("0x")).unwrap();
    let counter = addr(&p["dex.pmm_counter"]);
    let bases = p["dex.pmm_base_tokens"].as_array().unwrap();
    assert_eq!(bases.len(), 14);
    for b in bases {
        assert!(elfomo::listed(&raw, addr(b), counter).unwrap());
    }
    assert!(!elfomo::listed(&raw, counter, counter).unwrap());
    let code = hex::decode(include_str!("data/bsc_pmm_2026-12-07/elfomofi_router_bsc.hex").trim().trim_start_matches("0x")).unwrap();
    assert_eq!(code.len(), 4647);
    assert_eq!(format!("{:#x}", keccak256(&code)), p["dex.pmm_runtime_hashes"][0].as_str().unwrap());
    let lunar = hex::decode(include_str!("data/bsc_pmm_2026-12-07/lunarbase_impl_bsc_68f84351.hex").trim().trim_start_matches("0x")).unwrap();
    // Реализация LunarBase того дня; сменилась 24.12.2026 и 25.12.2026 — профиль сверяет tests/lunarbase_impl_1225.rs.
    assert_eq!(format!("{:#x}", keccak256(&lunar)), read(include_str!("data/lunarbase_2026-12-24/bsc.json"))["previous_code"]["keccak256"].as_str().unwrap());
}

/// Карточка CREATE: сеть 56, роли из профилей, runtime и привязки — те же, что в профилях и в записи исполнения.
#[test]
fn card_matches_profiles_and_record() {
    let card = read(include_str!("../ui/src/assets/pmm-bsc.json"));
    let cfg = config();
    let record = read(include_str!("data/bsc_pmm_2026-12-07/pmm_executor_bsc.json"));
    let (e, l) = (&cfg["profiles"]["elfomofi-bsc"], &cfg["profiles"]["lunarbase-bsc"]);
    assert_eq!((card["kind"].as_str(), card["chainId"].as_u64()), (Some("pmm_executor"), Some(56)));
    assert_eq!(card["elfomo"], e["dex.pmm_pool"]);
    assert_eq!(card["vault"], e["dex.vault"]);
    assert_eq!(card["lunar"], l["dex.pmm_pool"]);
    assert_eq!(card["counter"], e["dex.pmm_counter"]);
    assert_eq!(card["bases"], e["dex.pmm_base_tokens"]);
    assert_eq!(card["wrapped"], cfg["wrapped"]);
    for (id, p) in [("elfomofi-bsc", e), ("lunarbase-bsc", l)] {
        assert_eq!(p["dex.module_runtime_hashes"][0], card["runtimeKeccak"]);
        assert_eq!(p["dex.pmm_module_bindings"][0], card["bindings"][id]);
    }
    let data = hex::decode(card["data"].as_str().unwrap().trim_start_matches("0x")).unwrap();
    assert_eq!(hex::encode(Sha256::digest(&data)), card["creationSha256"].as_str().unwrap());
    assert_eq!(record["runtime_keccak"], card["runtimeKeccak"]);
    assert_eq!(record["creation_sha256"], card["creationSha256"]);
    let runtime = hex::decode(record["runtime"].as_str().unwrap().trim_start_matches("0x")).unwrap();
    assert_eq!(format!("{:#x}", keccak256(&runtime)), card["runtimeKeccak"].as_str().unwrap());
    // CREATE в записи вернул ровно этот runtime.
    for m in record["markets"].as_object().unwrap().values() {
        let created = m.get("results").or(m.get("zero_quote")).unwrap()["create"]["returnData"].clone();
        assert_eq!(hex::decode(created.as_str().unwrap().trim_start_matches("0x")).unwrap(), runtime);
    }
}

/// LunarBase через модуль на живом блоке: продажа 0.1 WBNB → USDT ровно по котировке модуля, покупка обратно на всю
/// выручку; кошелёк отдал ровно вход, у модуля нет ни монет, ни разрешений; отказы — с ожидаемыми ошибками.
#[test]
fn lunar_round_trip_through_module_is_exact_and_clean() {
    let record = read(include_str!("data/bsc_pmm_2026-12-07/pmm_executor_bsc.json"));
    let m = &record["markets"]["lunarbase"];
    let r = &m["results"];
    let n = |k: &str| word(&r[k]["returnData"]);
    for k in ["create", "wrap", "sell", "buy"] {
        assert_eq!(r[k]["status"], "0x1", "{k}");
    }
    let amount: U256 = m["amount"].as_str().unwrap().parse().unwrap();
    let sell: U256 = m["sell_quote"].as_str().unwrap().parse().unwrap();
    let buy: U256 = m["buy_quote"].as_str().unwrap().parse().unwrap();
    let wrapped = U256::from(10u64).pow(U256::from(18u8));
    assert_eq!((n("sell"), n("sold_usdt"), n("sold_wbnb")), (sell, sell, wrapped - amount));
    assert_eq!((n("buy"), n("bought_usdt"), n("bought_wbnb")), (buy, U256::ZERO, wrapped - amount + buy));
    for k in ["module_wbnb", "module_usdt", "module_allow_wbnb", "module_allow_usdt"] {
        assert_eq!(n(k), U256::ZERO, "{k}");
    }
    let selector = |s: &str| format!("0x{}", hex::encode(&keccak256(s.as_bytes())[..4]));
    for (k, err) in [("wrong_market", "InvalidOrder()"), ("wrong_token", "UnsupportedToken()"), ("expired", "InvalidOrder()"),
                     ("above", "InsufficientOutput()"), ("repeat", "UnsupportedToken()")] {
        assert_eq!((r[k]["status"].as_str(), r[k]["returnData"].as_str()), (Some("0x0"), Some(selector(err).as_str())), "{k}");
    }
}

/// ElfomoFi в BSC на записанном блоке: модуль размещён (CREATE вернул проверенный runtime), но роутер отвечает нулём
/// getAmountOut на все 14 пар в обе стороны и два объёма — и напрямую, и через модуль. Нулевая котировка = нет
/// маршрута (pools/elfomo/market.rs), бот ElfomoFi в BSC не торгует, пока роутер не котирует (открытый вопрос T511-01).
#[test]
fn elfomo_bsc_recorded_quotes_are_zero_for_every_pair() {
    let record = read(include_str!("data/bsc_pmm_2026-12-07/pmm_executor_bsc.json"));
    let z = record["markets"]["elfomofi"]["zero_quote"].as_object().unwrap();
    assert_eq!(z["create"]["status"], "0x1");
    let probes: Vec<_> = z.iter().filter(|(k, _)| k.starts_with("market") || k.starts_with("module")).collect();
    assert_eq!(probes.len(), 4 + 14 * 4);
    for (k, v) in probes {
        assert_eq!((v["status"].as_str(), word(&v["returnData"])), (Some("0x1"), U256::ZERO), "{k}");
    }
}
