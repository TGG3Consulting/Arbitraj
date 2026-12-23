//! Файл: tests/arbitrum_oracle_amm.rs
//! Что делает: решение 585 ч. 4 (проект newfam §5, запись R3) — оракульные AMM Arbitrum на записи своего узла
//! (tests/data/arbitrum_oracle_amm_<дата>/{nabla,brownfi}.json, tools/arbitrum_record/oracle_amm.py; #[ignore], пока
//! записи нет):
//! 1. свежесть (pools/oracle_fresh.rs, nabla_fresh.rs): у каждой ленты на каждом записанном блоке есть время цены
//!    (слово 3: publishTime из IPyth.getPriceUnsafe у BrownFi, updatedAt из latestRoundData Chainlink у Nabla) и предел
//!    из контракта (BrownFi minPriceAge, Nabla — getPriceFeed(актив) адаптера роутера, слово 1); запас = время цены +
//!    предел − время блока печатается по блокам (факт для dex.oracle_fresh_margin_s), Г4 — закрыта ответами;
//! 2. Nabla: лесенка quoteSwapExactTokensForTokens по каждой паре — выход растёт со входом; откаты — с текстом (их
//!    доля печатается: отличие «пусто» от «цена устарела»);
//! 3. BrownFi: у каждой пары фабрики есть ленты обоих токенов (priceFeedIds ≠ 0).
//!
//! Кто вызывает: cargo test. До записи — #[ignore]; снятие охраняет tests/record_ignore_guard.rs.
//! От чего зависит: только запись (формат — oracle_amm.py). Моков нет.

use std::path::PathBuf;

use alloy_primitives::U256;
use serde_json::Value;

/// Последняя по имени папка записи tests/data/arbitrum_oracle_amm_*. Паника — записи нет.
fn read(name: &str) -> Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("arbitrum_oracle_amm_")))
        .collect();
    dirs.sort();
    let dir = dirs.pop().expect("нет записи: tools/arbitrum_record/oracle_amm.py");
    serde_json::from_str(&std::fs::read_to_string(dir.join(name)).expect(name)).expect("json")
}

/// Слово i ответа eth_call (hex 0x…) как U256. Паника — ответа нет.
fn word(v: &Value, i: usize) -> U256 {
    let h = v["result"].as_str().expect("ответ");
    U256::from_str_radix(&h[2 + 64 * i..2 + 64 * (i + 1)], 16).expect("слово")
}

/// Селектор ошибки Pyth PriceFeedNotFound() (pyth-sdk-solidity PythErrors.sol): цену ленты в сеть ещё не приносили.
const NO_FEED: &str = "0x14aebe68";

/// Запас по каждой ленте блока: время цены + предел (по токену ленты) − время блока. Лента без цены в сети
/// (PriceFeedNotFound) печатается и пропускается; иной откат — паника.
fn margins(row: &Value, limit: impl Fn(&str) -> U256) -> Vec<i128> {
    let time = row["time"].as_u64().expect("time") as i128;
    row["publish"]
        .as_object()
        .expect("publish")
        .iter()
        .filter(|(t, p)| {
            let Some(e) = p["error"].as_str() else { return true };
            assert!(e.contains(NO_FEED), "лента {t}: {e}");
            println!("лента {t}: цены в сети нет (PriceFeedNotFound)");
            false
        })
        .map(|(t, p)| word(p, 3).to::<u64>() as i128 + limit(t).to::<u64>() as i128 - time)
        .collect()
}

#[test]
#[ignore = "код бота не зовёт: печатает запас ленты и сверяет квотер Nabla с собой; путь бота — tests/ladder_path_585.rs (arb/newfam)"]
fn nabla_freshness_and_ladder() {
    let rec = read("nabla.json");
    let markets = rec["markets"].as_array().expect("markets");
    let limit = |t: &str| {
        let feed = markets.iter().find_map(|m| m["feeds"].get(t)).expect("лента актива");
        word(feed, 1)
    };
    for row in rec["blocks"].as_array().expect("blocks") {
        println!("Nabla блок {}: запасы {:?}", row["block"], margins(row, limit));
        let quotes = row["quotes"].as_array().expect("quotes");
        let reverted = quotes.iter().filter(|q| q["answer"].get("error").is_some()).count();
        println!("Nabla блок {}: откатов квотера {reverted} из {}", row["block"], quotes.len());
        let mut last: Option<(&Value, &Value, U256)> = None;
        for q in quotes.iter().filter(|q| q["answer"].get("result").is_some()) {
            let out = word(&q["answer"], 0);
            if let Some((i, o, prev)) = last
                && *i == q["in"]
                && *o == q["out"]
            {
                assert!(out >= prev, "Nabla: выход не растёт со входом ({} → {})", q["in"], q["out"]);
            }
            last = Some((&q["in"], &q["out"], out));
        }
    }
}

#[test]
#[ignore = "код бота не зовёт: печатает запас ленты и сверяет запись BrownFi с собой; путь бота — tests/ladder_path_585.rs (arb/newfam)"]
fn brownfi_feeds_and_freshness() {
    let rec = read("brownfi.json");
    for ver in ["v2", "v3"] {
        let f = &rec[ver];
        let limit = word(&f["min_price_age"], 0);
        assert!(limit > U256::ZERO, "{ver}: minPriceAge");
        for p in f["pairs"].as_array().expect("pairs") {
            for (t, id) in p["feeds"].as_object().expect("feeds") {
                assert!(word(id, 0) != U256::ZERO, "{ver} {}: нет ленты токена {t}", p["pair"]);
            }
        }
        for row in rec["blocks"].as_array().expect("blocks") {
            println!("BrownFi {ver} блок {}: запасы {:?}", row["block"], margins(row, |_| limit));
        }
    }
}
