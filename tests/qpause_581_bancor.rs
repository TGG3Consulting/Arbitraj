//! Файл: tests/qpause_581_bancor.rs
//! Что делает: решение 581 (А, Б) на записи бота Ethereum 8792 (серверный ИИ 19.12.2026, qpause/server-prompt.md,
//! tests/data/qpause_581, sha256 — sha256.txt там же): голова H = 26 664 694, сеть 0x2f9e…ccb0, 31 конвертер
//! Bancor 2.1 (тип 3, веса 500 000 / 500 000), rateByPath по 10 сумм в обе стороны (k ∈ {10 … 100000} ppm баланса и
//! каждая + 7) и 2²⁵⁶ − 1; журнал dex.quoter_pause с 11:00 UTC (738 пауз).
//! - T1: math/bancor21 out по хранимым балансам и conversionFee == rateByPath до wei во всех 620 точках;
//! - T3: proven — все 62 стороны доказаны (порог годной точки ⌈100 / 0,11⌉ — dex.quoter_max_diff_pct eth_dex записи);
//!   точка ±1 wei, < 2 годных точек, пусто — не доказано;
//! - T4: input_for — наименьший вход с выходом не меньше точки; выше последней точки — None;
//! - T5: 2²⁵⁶ − 1 — у сети откат, у формулы None;
//! - T6: разбор 738 пауз — сколько сторон закрывает формула (стороны доказаны на H) и сколько прошло бы правилом
//!   «в нашу сторону» при потолке 50 % от нашего расчёта. Две оговорки (критик, повтор 8f4cb0e8b):
//!   (а) 728 пауз и 56 сторон — ВЕРХНЯЯ граница правила Б: посчитан только п. 1 (потолок 50 %), запрет видов и налогов
//!   (п. 2) и вторая сумма (п. 3) не считались — их на записи нет;
//!   (б) «формула закрывает все 57 сторон» доказано на одном блоке H = 26 664 694, а паузы были на более ранних блоках:
//!   вывод держится на том, что все 31 конвертер — один тип (тип 3, веса равны, тот же код StandardPoolConverter), а не
//!   на проверке тех же блоков.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{math::bancor21, check::quoter_favour, quote::side_fit}, flate2, sha2.

use std::collections::{BTreeMap, BTreeSet};

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::venues::bsc_dex::check::quoter_favour::over_ours;
use arb::venues::bsc_dex::math::bancor21::{Hop, input_for, out, proven};
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const DIR: &str = "tests/data/qpause_581";

/// Файл записи, сверенный с sha256.txt. Ошибок нет (тест падает).
fn file(name: &str) -> Vec<u8> {
    let b = std::fs::read(format!("{DIR}/{name}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(name)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want, "{name}");
    b
}

/// Целое записи (число JSON без потери знаков — serde_json arbitrary_precision — или строка). Ошибок нет.
fn big(v: &Value) -> U256 {
    v.to_string().trim_matches('"').parse().unwrap()
}

/// Сторона записи: шаг, точки (вход, выход), точки 2²⁵⁶ − 1 (выход — текст отката).
struct Path {
    hop: Hop,
    points: Vec<LadderPoint>,
    max: Vec<(U256, String)>,
}

/// Стороны записи по (конвертер, направление) — максимальные суммы присоединены к своему направлению.
fn paths() -> BTreeMap<(String, String), Path> {
    let raw = file("bancor_26664694.json.gz");
    let d: Value = serde_json::from_reader(flate2::read::GzDecoder::new(&raw[..])).unwrap();
    assert_eq!(d["head"], 26_664_694);
    let mut out: BTreeMap<(String, String), Path> = BTreeMap::new();
    for p in d["paths"].as_array().unwrap() {
        let pool = p["pool"].as_str().unwrap().to_lowercase();
        let c = &d["converters"][&pool];
        let toks: Vec<String> =
            c["connectorTokens"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_lowercase()).collect();
        let at = |i: usize| p["path"][i].as_str().unwrap().to_lowercase();
        let bal = |t: &str| big(&c["balances"][toks.iter().position(|x| x == t).unwrap()]);
        let hop = Hop { source: bal(&at(0)), target: bal(&at(2)), fee_ppm: c["conversionFee"].as_u64().unwrap() as u32 };
        let e = out.entry((pool, at(0))).or_insert(Path { hop, points: vec![], max: vec![] });
        assert_eq!(e.hop, hop);
        for q in p["points"].as_array().unwrap() {
            let (x, y) = (big(&q["in"]), q["out"].as_str().unwrap().to_string());
            match y.parse::<U256>() {
                Ok(y) => e.points.push(LadderPoint { amount_in: x, amount_out: y }),
                Err(_) => e.max.push((x, y)),
            }
        }
    }
    out
}

#[test]
fn t1_t3_t5_formula_equals_rate_by_path_to_wei() {
    let all = paths();
    assert_eq!(all.len(), 62);
    let min_out = min_units_for("0.11".parse().unwrap()).unwrap();
    let (mut points, mut max) = (0, 0);
    for ((pool, input), p) in &all {
        for pt in &p.points {
            assert_eq!(out(&[p.hop], pt.amount_in), Some(pt.amount_out), "{pool} {input} {}", pt.amount_in);
            points += 1;
        }
        // T3: доказано; точка ±1 wei, мало годных точек, пусто — нет.
        assert!(proven(&[p.hop], &p.points, min_out), "{pool} {input}");
        let mut off = p.points.clone();
        off[0].amount_out += U256::ONE;
        assert!(!proven(&[p.hop], &off, min_out));
        let mut outs: Vec<U256> = p.points.iter().map(|x| x.amount_out).collect();
        outs.sort_unstable();
        assert!(proven(&[p.hop], &p.points, outs[outs.len() - 2]));
        // Порог выше всех выходов — годных точек нет (точки ниже порога не считаются).
        assert!(!proven(&[p.hop], &p.points, outs[outs.len() - 1] + U256::ONE));
        assert!(!proven(&[p.hop], &[], min_out));
        // T5: 2²⁵⁶ − 1 — у сети откат, у формулы None.
        for (x, why) in &p.max {
            assert_eq!(*x, U256::MAX);
            assert!(why.starts_with("revert"));
            assert_eq!(out(&[p.hop], *x), None);
            max += 1;
        }
    }
    assert_eq!((points, max), (620, 2));
}

#[test]
fn t4_input_for_is_least_input() {
    for p in paths().values() {
        let mut pts = p.points.clone();
        pts.sort_by_key(|x| x.amount_in);
        let last = pts.last().unwrap();
        for pt in &pts {
            let x = input_for(&[p.hop], last.amount_in, pt.amount_out).unwrap();
            assert!(x <= pt.amount_in && out(&[p.hop], x).unwrap() >= pt.amount_out);
            assert!(x == U256::ONE || out(&[p.hop], x - U256::ONE).unwrap() < pt.amount_out);
        }
        assert_eq!(input_for(&[p.hop], last.amount_in, last.amount_out + U256::ONE), None);
    }
}

/// Строка после метки до конца строки. Ошибок нет (тест падает).
fn line<'a>(t: &'a str, key: &str) -> &'a str {
    t.split(key).nth(1).unwrap().lines().next().unwrap()
}

#[test]
fn t6_pauses_closed_by_formula_and_by_favour_cap_50() {
    let all = paths();
    let raw = file("pauses.json");
    let rows: Vec<Value> = serde_json::from_slice(&raw).unwrap();
    let cap = Decimal::from(50u8);
    let (mut pauses, mut favour, mut stay) = (0, 0, 0);
    let mut sides: BTreeMap<(String, String), bool> = BTreeMap::new();
    let mut pools = BTreeSet::new();
    for r in &rows {
        let t = r["text"].as_str().unwrap();
        if !t.contains("ПАУЗА ПУЛА") {
            continue;
        }
        pauses += 1;
        assert!(t.contains("bancor-v21-ethereum"));
        let id = line(t, "Пул: 0x");
        let pool = format!("0x{}", &id[id.len() - 40..]).to_lowercase();
        let side = line(t, "Сторона: ").to_string();
        let (a, b) = line(t, "Причина: ").split_once(" против квотера ").unwrap();
        let local: U256 = a.rsplit(' ').next().unwrap().parse().unwrap();
        let remote: U256 = b.split(':').next().unwrap().parse().unwrap();
        assert!(remote > local, "все паузы — квотер выше нашего");
        let ok = over_ours(local, remote).is_some_and(|o| o <= cap);
        if ok { favour += 1 } else { stay += 1 }
        *sides.entry((pool.clone(), side)).or_insert(true) &= ok;
        pools.insert(pool);
    }
    // Формула: обе стороны каждого конвертера пауз доказаны на H — котировка формулой совпадает с квотером.
    let min_out = min_units_for("0.11".parse().unwrap()).unwrap();
    for pool in &pools {
        let both: Vec<_> = all.iter().filter(|((p, _), _)| p == pool).collect();
        assert_eq!(both.len(), 2, "{pool}");
        assert!(both.iter().all(|(_, p)| proven(&[p.hop], &p.points, min_out)), "{pool}");
    }
    assert_eq!((pauses, sides.len(), pools.len()), (738, 57, 31));
    // Правило «в нашу сторону» при 50 % от нашего (если бы стороны остались на хорде): паузы и стороны.
    assert_eq!((favour, stay), (728, 10));
    assert_eq!(sides.values().filter(|ok| **ok).count(), 56);
}
