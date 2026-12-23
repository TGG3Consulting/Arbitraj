//! Файл: tests/arbitrum_forks_585_live.rs
//! Что делает: решение 585 — проверка узлом DEX вида «пара x·y = k» справочника config/first_run_dex.json (chainId 42161)
//! на записи публичного узла (tools/arbitrum_record/forks_585.py): factory() каждой пары = dex.factory; комиссия,
//! измеренная симуляцией swap() (наименьшая, которую принимает пара), = комиссии строки справочника (dex.v2_fee_pct или
//! геттер пары / dex.v2_fee_denominator); выход math/v2 с этой комиссией = выходу, принятому парой; у CREATE2 адрес пары =
//! CREATE2(фабрика, токены, dex.pool_code_hashes). Пометку «требует проверки узлом» снимает только такая сверка:
//! строка со ссылкой «сверено узлом: …forks_585…» без сошедшейся записи — ошибка.
//! Кто вызывает: cargo test. От чего зависит: tests/data/arbitrum_forks_585_2026-12-23/v2.json, arb::…::math::v2.

use std::str::FromStr;

use alloy_primitives::{Address, B256, U256, keccak256};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::venues::bsc_dex::math::v2;

const RECORD: &str = "arbitrum_forks_585_2026-12-23";
const VERIFIED: &str = "сверено узлом: tests/data/arbitrum_forks_585_2026-12-23";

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

/// Комиссия пары в процентах по настройкам строки: постоянная или геттер пары / делитель. None — настроек нет.
fn row_fee_pct(s: &Value, pair: &Value) -> Option<Decimal> {
    if let Some(pct) = s["dex.v2_fee_pct"].as_str() {
        return Some(Decimal::from_str(pct).unwrap());
    }
    let got = uint(&pair["state"][s["dex.v2_fee_method"].as_str()?])?.to::<u64>();
    let base = s["dex.v2_fee_denominator"].as_u64()?;
    Some(Decimal::from(got) * Decimal::ONE_HUNDRED / Decimal::from(base))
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
            let salt = keccak256([token("token0").as_slice(), token("token1").as_slice()].concat());
            let want = factory.create2(salt, B256::from_str(hash).unwrap());
            if want != Address::from_str(pair).unwrap() {
                return Err(format!("{pair}: адрес ≠ CREATE2"));
            }
        }
        let pct = row_fee_pct(s, p).ok_or("комиссия не задана")?;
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

/// Любая ссылка «сверено узлом: tests/data/<папка>» справочника указывает на существующую запись.
#[test]
fn checked_rows_name_an_existing_record() {
    for r in read("config/first_run_dex.json").as_array().unwrap() {
        let source = r["source"].as_str().unwrap();
        let Some((_, tail)) = source.split_once("сверено узлом: ") else { continue };
        let dir = tail.split(' ').next().unwrap();
        let path = format!("{}/{dir}", env!("CARGO_MANIFEST_DIR"));
        assert!(std::path::Path::new(&path).is_dir(), "{}: записи {dir} нет", r["id"]);
    }
}

#[test]
fn verified_rows_match_the_node_record() {
    let book = read("config/first_run_dex.json");
    let rec = read(&format!("tests/data/{RECORD}/v2.json"));
    let recs = rec.as_array().unwrap();
    let mut errors = Vec::new();
    let mut verified = 0;
    for r in recs {
        let id = r["id"].as_str().unwrap();
        let row = row(&book, id);
        let lifted = row["source"].as_str().unwrap().contains(VERIFIED);
        match check(r, row) {
            Ok(n) if lifted => {
                println!("{id}: сошлось, точных границ {n}");
                verified += 1;
            }
            Err(why) if lifted => errors.push(format!("{id}: пометка снята, а сверка не сошлась — {why}")),
            Ok(n) => println!("{id}: запись сошлась ({n}), пометка оставлена — причина в source"),
            Err(why) => println!("{id}: пометка на месте — {why}"),
        }
    }
    let listed = book.as_array().unwrap().iter().filter(|r| r["source"].as_str().unwrap().contains(VERIFIED));
    assert_eq!(listed.count(), verified, "строка со ссылкой на запись, которой в записи нет");
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    assert!(verified > 0);
}
