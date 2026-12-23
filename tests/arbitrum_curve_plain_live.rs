//! Файл: tests/arbitrum_curve_plain_live.rs
//! Что делает: решение 472 (T450-02, T472-01, T472-02) — виды curve_stableswap_plain и curve_stableswap_meta (Curve
//! StableSwap 2021) на записи своего узла Arbitrum: (1) состояние собирается тем же кодом, что у бота
//! (load_curve_plain::calls / load_curve_meta::calls → ответы по (адрес, calldata) → state_with: A_precise(),
//! A_PRECISION = 100, строгая сходимость, pair_d у plain-пула из двух монет, у метапула — курс LP = get_virtual_price
//! базового пула; метка ETH 0xEeee… — обёртка WETH; ema — ответ ma_exp_time()); (2) наш выход
//! (exchange_out_t и save_p модели stable_ema) = get_dy пула на каждой записанной сумме и паре (i, j) — побайтно;
//! (3) симуляция exchange на тех же суммах (eth_call с подменой баланса и разрешения): пул отдал выход — наш выход
//! тот же, пул откатил — наша котировка None; (4) A состояния бота (d.amp) = формула _A() рампы; (5)
//! селектор exchange из ABI бота (IStableSwapV1) — в записанном коде 2pool и реализаций (arbitrum_curve_code_*).
//! Кто вызывает: cargo test. До записи — #[ignore].
//! От чего зависит: tests/data/arbitrum_curve_plain_<дата>/ (tools/arbitrum_record/curve_plain.py),
//! arb::venues::bsc_dex::{pools::{load_curve, load_curve_plain, load_curve_meta}, math::{stableswap_v1, stable_ema}}.

use std::path::PathBuf;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, address, hex};
use serde_json::Value;

use arb::core::types::{PoolState, StableData};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bsc_dex::math::stable_ema;
use arb::venues::bsc_dex::math::stableswap_v1::{Template, exchange_out_t};
use arb::venues::bsc_dex::pools::abi_curve::IStableSwapV1;
use arb::venues::bsc_dex::pools::load_curve::Raw;
use arb::venues::bsc_dex::pools::{load_curve_meta, load_curve_plain};

/// WETH Arbitrum One — dex.native_wrapped площадки arb_dex (docs/notes/arbitrum/dex-settings-arbitrum.md §0).
const WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
const NATIVE: Address = address!("0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE");

/// Последняя по имени папка записи tests/data/arbitrum_curve_plain_*. Паника — записи нет.
fn data_dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("arbitrum_curve_plain_"))
        })
        .collect();
    dirs.sort();
    dirs.pop()
        .expect("нет записи: tools/arbitrum_record/curve_plain.py")
}

fn read(name: &str) -> Value {
    let text = std::fs::read_to_string(data_dir().join(name)).expect(name);
    serde_json::from_str(&text).expect("json")
}

fn bad(what: String) -> GatewayError {
    GatewayError::new(ErrorCode::BadResponse, None, what)
}

/// Ответ {"result": "0x…"} → байты; откат или нет ответа — Err(текст).
fn answer(v: Option<&Value>) -> Result<Bytes, String> {
    match v.and_then(|x| x.get("result")).and_then(|h| h.as_str()) {
        Some(h) => Ok(Bytes::from(hex::decode(h).expect("hex"))),
        None => Err(v.map_or_else(|| "нет ответа".to_string(), |x| x["error"].to_string())),
    }
}

fn addr(v: &Value) -> Address {
    v.as_str().expect("адрес").parse().expect("адрес")
}

/// Ключ ответа записи: «адрес|calldata» в нижнем регистре (curve_plain_pools.py key).
fn key(to: Address, data: &[u8]) -> String {
    format!("{to:#x}|0x{}", hex::encode(data))
}

fn coins(p: &Value) -> Vec<Address> {
    p["coins"].as_array().unwrap().iter().map(addr).collect()
}

/// decimals() всех монет пула ответили. Иначе бот пул не загружает (load_curve_plain.rs read — `tokens.decimals(…)?`):
/// в записи 23.12.2026 такой один — 0xd7bb…67b5, монета 0x3aef…9378 откатывает decimals().
fn loads(p: &Value) -> bool {
    let ok = coins(p).iter().all(|c| {
        *c == NATIVE || answer(p["decimals"].get(format!("{c:#x}"))).is_ok_and(|b| b.len() == 32)
    });
    if !ok {
        println!("{}: decimals() монеты не ответил — бот пул не загружает", p["pool"]);
    }
    ok
}

/// Raw пула по записанным ответам на вызовы бота и decimals монет (метка ETH — 18).
fn raw_of(p: &Value) -> Raw {
    let pool = addr(&p["pool"]);
    let (calls, tail) = match p["kind"].as_str() {
        Some("meta") => load_curve_meta::calls(pool, addr(&p["base"])),
        _ => load_curve_plain::calls(pool),
    };
    let got = calls
        .iter()
        .map(|(to, d)| answer(p["answers"].get(key(*to, d))))
        .collect();
    let decimals = coins(p)
        .iter()
        .map(|c| {
            if *c == NATIVE {
                return 18;
            }
            let b = answer(p["decimals"].get(format!("{c:#x}"))).expect("decimals");
            U256::from_be_slice(&b).to::<u8>()
        })
        .collect();
    Raw {
        pool,
        got,
        tail,
        decimals,
    }
}

/// Состояние пары (i, j) пула кодом бота. Паника — состояние не собралось.
fn state(p: &Value, raw: &Raw, i: usize, j: usize) -> StableData {
    let cs: Vec<Address> = coins(p)
        .iter()
        .map(|c| if *c == NATIVE { WETH } else { *c })
        .collect();
    let pair = if cs[i] < cs[j] {
        (cs[i], cs[j])
    } else {
        (cs[j], cs[i])
    };
    let st = match p["kind"].as_str() {
        Some("meta") => load_curve_meta::state_with(raw, pair, &bad),
        _ => load_curve_plain::state_with(raw, pair, Some(WETH), &bad),
    };
    let PoolState::StableSwap(d) = st.unwrap_or_else(|e| panic!("{}: {e:?}", p["pool"])) else {
        panic!("не StableSwap")
    };
    assert_eq!(d.amp_precision, U256::from(100u8));
    assert!(d.strict);
    assert_eq!(d.pair_d, p["kind"] != "meta" && cs.len() == 2);
    *d
}

/// Наш выход на dx: (exchange_out_t, пройдёт ли save_p модели stable_ema — у пула без оракула всегда да).
fn ours(p: &Value, raw: &Raw, i: usize, j: usize, dx: U256) -> (Option<U256>, bool) {
    let d = state(p, raw, i, j);
    let t = Template {
        amp_precision: d.amp_precision,
        max_rounds: d.max_rounds,
        strict: d.strict,
        pair_d: d.pair_d,
    };
    let out = exchange_out_t(i, j, dx, &d.balances, &d.rates, d.amp, d.fee, &t);
    let ema = !d.ema || stable_ema::passes(i, j, dx, &d.balances, &d.rates, d.amp, &t).is_some();
    (out, ema)
}

/// Котировка бота (pool_quote.rs): выход, если и save_p не откатит.
fn quote(p: &Value, raw: &Raw, i: usize, j: usize, dx: U256) -> Option<U256> {
    let (out, ema) = ours(p, raw, i, j, dx);
    out.filter(|_| ema)
}

fn uint(h: &str) -> U256 {
    U256::from_be_slice(&hex::decode(h).unwrap())
}

/// Наш выход = get_dy пула на каждой записанной сумме и паре.
#[test]
fn math_equals_get_dy() {
    let mut checked = 0;
    for p in read("pools.json").as_array().unwrap().iter().filter(|p| loads(p)) {
        let raw = raw_of(p);
        for q in p["get_dy"].as_array().unwrap() {
            let (i, j) = (
                q["i"].as_u64().unwrap() as usize,
                q["j"].as_u64().unwrap() as usize,
            );
            let dx = U256::from_str_radix(q["dx"].as_str().unwrap(), 10).unwrap();
            let Some(h) = q.get("result").and_then(|h| h.as_str()) else {
                continue;
            };
            // get_dy не проверяет save_p — сверяется выход без модели save_p.
            assert_eq!(
                ours(p, &raw, i, j, dx).0,
                Some(uint(h)),
                "{} {i}->{j} dx {dx}",
                p["pool"]
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "ни одной сверки");
}

/// Симуляция exchange (T472-02): пул отдал выход — наш тот же; пул откатил — наша котировка None.
#[test]
fn model_revert_equals_pool_revert() {
    let (mut ok, mut reverted) = (0, 0);
    for p in read("pools.json").as_array().unwrap().iter().filter(|p| loads(p)) {
        let raw = raw_of(p);
        for s in p["exchange_sim"].as_array().into_iter().flatten() {
            // Подмена не подтверждена (слот не найден / проверка не прошла) — строка не доказательство.
            if s["ok"].is_null() || s["override_ok"] == Value::Bool(false) {
                continue;
            }
            let (i, j) = (
                s["i"].as_u64().unwrap() as usize,
                s["j"].as_u64().unwrap() as usize,
            );
            let dx = U256::from_str_radix(s["dx"].as_str().unwrap(), 10).unwrap();
            let o = quote(p, &raw, i, j, dx);
            if s["ok"] == Value::Bool(true) {
                let want = uint(s["result"].as_str().unwrap());
                assert_eq!(o, Some(want), "{} {i}->{j} {dx}", p["pool"]);
                ok += 1;
            } else {
                assert_eq!(
                    o, None,
                    "{} {i}->{j} {dx}: пул откатил ({})",
                    p["pool"], s["revert"]
                );
                reverted += 1;
            }
        }
    }
    println!("симуляций: выход {ok}, откат {reverted}");
    assert!(ok > 0, "ни одной симуляции с выходом");
}

/// Рампа A: A, с которым бот считает пул (state_with → d.amp), = формула _A() по initial / future на блоке записи
/// (Plain2Basic.vy f389123 L230-L247).
#[test]
fn a_precise_matches_ramp() {
    let now = U256::from(read("meta.json")["timestamp"].as_u64().unwrap());
    let mut checked = 0;
    for p in read("pools.json").as_array().unwrap().iter().filter(|p| loads(p)) {
        let pool = addr(&p["pool"]);
        let a = |s: &str| {
            let sel = &alloy_primitives::keccak256(s)[..4];
            U256::from_be_slice(&answer(p["answers"].get(key(pool, sel))).expect(s))
        };
        let (a0, a1) = (a("initial_A()"), a("future_A()"));
        let (t0, t1) = (a("initial_A_time()"), a("future_A_time()"));
        let want = match now < t1 {
            true if a1 > a0 => a0 + (a1 - a0) * (now - t0) / (t1 - t0),
            true => a0 - (a0 - a1) * (now - t0) / (t1 - t0),
            false => a1,
        };
        assert_eq!(state(p, &raw_of(p), 0, 1).amp, want, "{pool}: A состояния бота");
        checked += 1;
    }
    assert!(checked > 0, "ни одного пула");
}

/// Код контрактов Curve (адрес → байты) из записи tests/data/arbitrum_curve_code_* (curve_code.py). Паника — записи нет.
fn recorded_code() -> Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("arbitrum_curve_code_")))
        .collect();
    dirs.sort();
    let file = dirs.pop().expect("нет записи: tools/arbitrum_record/curve_code.py").join("code.json.gz");
    let gz = flate2::read::GzDecoder::new(std::fs::File::open(file).expect("code.json.gz"));
    serde_json::from_reader(gz).expect("json")
}

/// Есть ли в коде контракта PUSH4 селектора бота. Паника — контракта нет в записи.
fn has_selector(code: &Value, contract: &str, selector: [u8; 4]) -> bool {
    let hex_code = code[contract.to_lowercase()].as_str().unwrap_or_else(|| panic!("{contract}: кода нет в записи"));
    hex_code.contains(&format!("63{}", hex::encode(selector)))
}

/// Шаг CURVE исполнителя зовёт exchange(int128,int128,uint256,uint256): селектор ABI бота есть в записанном коде 2pool
/// и каждой реализации.
#[test]
fn exchange_selector_in_code() {
    let code = recorded_code();
    let mut checked = 0;
    for a in read("code.json").as_object().unwrap().keys() {
        assert!(has_selector(&code, a, IStableSwapV1::exchangeCall::SELECTOR), "{a}: нет exchange бота");
        checked += 1;
    }
    assert!(checked > 0, "ни одного контракта");
}
