//! Файл: tests/arbitrum_forks_585_live.rs
//! Что делает: решение 585 — записанные узлом факты DEX вида «пара x·y = k» справочника config/first_run_dex.json (chainId
//! 42161; tools/arbitrum_record/forks_585.py, публичный узел): factory() каждой пары = dex.factory строки; выход math/v2 с
//! комиссией DEX = выходу, который пара принимает в симуляции swap(), ниже комиссии пара откатывает; комиссия, хеш CREATE2
//! строки (если заданы) = измеренным. Адрес протокола этим НЕ доказан: пометку «требует проверки узлом» тест не снимает и не
//! требует снять. DEX, чья сверка не сошлась, — в списке UNMATCHED с причиной.
//! Кто вызывает: cargo test. От чего зависит: tests/data/arbitrum_forks_585_2026-12-23/v2.json, arb::…::math::v2.

use std::str::FromStr;

use alloy_primitives::{Address, B256, U256, keccak256};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::venues::bsc_dex::math::v2;

const RECORD: &str = "arbitrum_forks_585_2026-12-23";
/// DEX записи, где формула пары V2 с одной комиссией не подтверждена (docs/notes/arbitrum/dex-settings-arbitrum.md §12):
/// TWAMM, своя формула комиссии, пара другой фабрики, пустые пары.
const UNMATCHED: &[&str] = &[
    "fraxswap_arbitrum",
    "oasisswap",
    "antfarm-arbitrum",
    "kaleidoswap-arbitrum",
];

fn read(path: &str) -> Value {
    let full = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&full).expect(path)).expect("json")
}

/// Строка справочника Arbitrum по id. Паника — строки нет.
fn row<'a>(book: &'a Value, id: &str) -> &'a Value {
    let rows = book.as_array().unwrap();
    rows.iter().find(|r| r["chain_id"] == 42161 && r["id"] == id).expect("строка справочника")
}

/// Слово ответа геттера; откат или не слово — None.
fn uint(v: &Value) -> Option<U256> {
    let h = v["result"].as_str()?.strip_prefix("0x")?;
    (h.len() == 64).then(|| U256::from_str_radix(h, 16).unwrap())
}

fn num(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

/// Комиссия пары в процентах: из строки справочника — постоянная или геттер пары / делитель; не задана — измеренная
/// (наибольшая из сторон DEX: у мелких резервов граница ниже из-за целых чисел). None — ни строки, ни измерения.
fn fee_pct(s: &Value, pair: &Value, measured: Option<u64>) -> Option<Decimal> {
    if let Some(pct) = s["dex.v2_fee_pct"].as_str() {
        return Some(Decimal::from_str(pct).unwrap());
    }
    if let (Some(m), Some(base)) =
        (s["dex.v2_fee_method"].as_str(), s["dex.v2_fee_denominator"].as_u64())
    {
        let got = uint(&pair["state"][m])?.to::<u64>();
        return Some(Decimal::from(got) * Decimal::ONE_HUNDRED / Decimal::from(base));
    }
    measured.map(|ppm| Decimal::from(ppm) / Decimal::from(10_000))
}

/// Наибольшая измеренная комиссия сторон пары, ppm. None — обмен не принят ни на одной комиссии.
fn measured(pair: &Value) -> Option<u64> {
    let sides = pair["sides"].as_array()?;
    sides.iter().filter_map(|x| x["fee_ppm"].as_u64()).max()
}

/// Сверка DEX записи со строкой справочника: Ok — сторон с точной границей комиссии; Err — что не сошлось.
fn check(rec: &Value, row: &Value) -> Result<usize, String> {
    let s = &row["settings"];
    let factory = Address::from_str(s["dex.factory"].as_str().unwrap()).unwrap();
    let pairs = rec["pairs"].as_array().unwrap();
    let mut exact = 0;
    for p in pairs {
        let pair = p["pair"].as_str().unwrap();
        let of = uint(&p["state"]["factory()"]).ok_or(format!("{pair}: factory() не ответил"))?;
        if Address::from_word(B256::from(of)) != factory {
            return Err(format!("{pair}: factory() ≠ dex.factory"));
        }
        if let Some(hash) = s["dex.pool_code_hashes"][0].as_str() {
            let token = |k: &str| Address::from_str(p[k].as_str().unwrap()).unwrap();
            let mut salt = [token("token0").as_slice(), token("token1").as_slice()].concat();
            // Solidly: соль — ещё и признак stable пары (abi.encodePacked(token0, token1, stable)).
            if let Some(stable) = uint(&p["state"]["stable()"]) {
                salt.push(u8::from(!stable.is_zero()));
            }
            let want = factory.create2(keccak256(salt), B256::from_str(hash).unwrap());
            if want != Address::from_str(pair).unwrap() {
                return Err(format!("{pair}: адрес ≠ CREATE2"));
            }
        }
        // Комиссия у пар своя (геттер или вид Solidly) — измеренная этой пары; иначе — одна на DEX.
        let own = s["dex.kind"] == "solidly_v1" || ["swapFee()", "fee()"].iter().any(|g| uint(&p["state"][*g]).is_some());
        let found = if own { measured(p) } else { pairs.iter().filter_map(measured).max() };
        let pct = fee_pct(s, p, found).ok_or("комиссия не измерена")?;
        let fee = v2::fee_ratio(pct).ok_or("комиссия не число")?;
        for side in p["sides"].as_array().into_iter().flatten() {
            let Some(measured) = side["fee_ppm"].as_u64() else { continue };
            // Мелкие резервы: соседние комиссии дают тот же целый выход — граница ниже комиссии пары, выше — никогда.
            let ppm = pct * Decimal::from(10_000);
            if Decimal::from(measured) > ppm {
                return Err(format!("{pair}: пара берёт {measured} ppm, строка — {ppm}"));
            }
            let ours = v2::amount_out(num(&side["dx"]), num(&side["r_in"]), num(&side["r_out"]), fee);
            for x in side["probe"].as_array().unwrap() {
                let (out, taken) = (num(&x["out"]), x.get("result").is_some());
                match x["case"].as_str().unwrap() {
                    "fee" if !taken || ours.is_none_or(|o| o > out) => {
                        return Err(format!("{pair}: наш выход {ours:?}, пара приняла {out}"));
                    }
                    "fee-1" if taken => return Err(format!("{pair}: принята комиссия ниже измеренной")),
                    _ => {}
                }
            }
            exact += usize::from(Decimal::from(measured) == ppm);
        }
    }
    match exact {
        0 => Err("ни одной точной границы комиссии".into()),
        n => Ok(n),
    }
}

#[test]
fn recorded_pairs_match_bot_math_and_directory() {
    let book = read("config/first_run_dex.json");
    let rec = read(&format!("tests/data/{RECORD}/v2.json"));
    let mut errors = Vec::new();
    for r in rec.as_array().unwrap() {
        let id = r["id"].as_str().unwrap();
        match (check(r, row(&book, id)), UNMATCHED.contains(&id)) {
            (Ok(n), false) => println!("{id}: сошлось, точных границ {n}"),
            (Err(why), true) => println!("{id}: не сошлось, как записано — {why}"),
            (Ok(n), true) => errors.push(format!("{id}: сошлось ({n}) — убери из UNMATCHED")),
            (Err(why), false) => errors.push(format!("{id}: {why}")),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
