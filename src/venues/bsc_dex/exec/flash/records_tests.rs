//! Файл: venues/bsc_dex/exec/flash/records_tests.rs
//! Что делает: решение 579, этап 4 — тесты Т9 проекта 14.1 `flash_sim_<сеть>` на ВСЕХ записях живой симуляции
//! заёмщика FlashCycle в tests/data/flash_v1_<сеть>_live_<дата>_<метка>/ — и вшитых (exec/flash/records.rs RECORDS), и
//! ждущих проверки судьи (в RECORDS их ещё нет, развёртывание они не открывают):
//! итог summary.json выводится заново из сырых ответов узла raw_rpc.json той же записи, без моков:
//! - chain_id и block записи = ответы eth_chainId и eth_blockNumber; flash_runtime_sha256 = код этой сборки
//!   (contracts/out/flash, code.rs); executor_version и executor_runtime_sha256 — код исполнителя этой сборки
//!   (exec_set.rs: v5, v6; v7 — с решением 584);
//! - каждому кредитору с пробой (поле gas) — свой eth_simulateV1 по порядку: ok = вызов flash (второй вызов блока)
//!   без отката, у Aave ещё «чужой займ» (третий) откатился (И3); cycle_done = есть лог CycleDone с адреса заёмщика
//!   (получатель вызова flash) — И1, И7; profit_ok записи = cycle_done (minProfit = 0 в пробе);
//! - код в stateOverrides каждой пробы = код заёмщика и коды исполнителя этой сборки (codes_ok; В2 критики);
//! - принятый кредитор записи — тот, что принимает deploy_gate (одно правило Case::accepted).
//!   Запись снимает scripts/record_flash_sim.py. Подмена кода в настоящей записи должна быть отвергнута.
//!
//! Кто вызывает: cargo test (модуль подключён в exec/flash/mod.rs под cfg(test)).
//! От чего зависит: exec/flash/{records, deploy_gate, code, abi}.rs, serde_json, tests/data записей.
//! Настройки: нет.

use alloy::sol_types::SolEvent;
use serde_json::Value;

use super::abi::FlashCycle::CycleDone;
use super::deploy_gate::Summary;
use super::super::executor::code::Version;
use super::super::executor::{deploy_gate as exec_gate, live_proof};
use super::{code, deploy_gate, exec_set, records};

/// Запись на диске: каталог (от корня репозитория) и текст summary.json.
pub(crate) struct Disk {
    pub dir: String,
    pub text: String,
}

/// Что делает: все каталоги tests/data/flash_v1_*_live_* по имени. Каталогов нет или вшитой записи нет среди них —
/// паника теста (проверка не должна молча стать пустой).
pub(crate) fn on_disk() -> Vec<Disk> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut dirs: Vec<String> = std::fs::read_dir(root.join("tests/data"))
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().ok())
        .filter(|n| n.starts_with("flash_v1_") && n.contains("_live_"))
        .map(|n| format!("tests/data/{n}"))
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "записей живой симуляции в tests/data нет");
    assert!(records::RECORDS.iter().all(|r| dirs.iter().any(|d| d == r.dir)), "вшитая запись вне tests/data");
    dirs.into_iter()
        .map(|dir| Disk { text: std::fs::read_to_string(root.join(&dir).join("summary.json")).unwrap(), dir })
        .collect()
}

/// Что делает: JSON файла записи. Принимает: каталог записи (от корня репозитория), имя файла. Ошибок нет (паника теста).
pub(crate) fn file(dir: &str, name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir).join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Что делает: hex-число ответа узла. Ошибок нет (паника теста).
fn hex_u64(v: &Value) -> u64 {
    u64::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

/// Что делает: (ok, cycle_done) пробы по ответу eth_simulateV1 и её параметрам; Aave — ещё «чужой займ» откатился.
fn derive(entry: &Value, aave: bool) -> (bool, bool) {
    let calls = &entry["response"]["result"][0]["calls"];
    let borrower = entry["params"][0]["blockStateCalls"][0]["calls"][1]["to"].as_str().unwrap().to_ascii_lowercase();
    let main = &calls[1];
    let foreign_ok = !aave || calls[2]["status"].as_str() == Some("0x0");
    let ok = main["status"].as_str() == Some("0x1") && foreign_ok;
    let topic = format!("{:#x}", CycleDone::SIGNATURE_HASH);
    let done = main["logs"].as_array().is_some_and(|logs| {
        logs.iter().any(|lg| {
            lg["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(&borrower))
                && lg["topics"][0].as_str().is_some_and(|t| t.eq_ignore_ascii_case(&topic))
        })
    });
    (ok, done)
}

/// Что делает: В2 критики этапа 4 — код в stateOverrides пробы: у заёмщика (получатель вызова flash) — код заёмщика
/// этой сборки (code.rs runtime), прочие подменённые коды — коды исполнителя версии записи (exec_set.rs runtime_codes;
/// hex без «0x», перевод строки в конце файла артефакта отброшен при сверке). Ошибки (текст): чего нет или не совпало.
pub(crate) fn codes_ok(entry: &Value, v: Version) -> Result<(), String> {
    let over = entry["params"][0]["blockStateCalls"][0]["stateOverrides"].as_object().ok_or("нет stateOverrides")?;
    let to = entry["params"][0]["blockStateCalls"][0]["calls"][1]["to"].as_str().ok_or("нет вызова flash")?;
    let (mut flash, mut rest) = (None, Vec::new());
    for (addr, o) in over {
        let hex = o["code"].as_str().ok_or_else(|| format!("{addr}: нет code"))?;
        let b = alloy_primitives::hex::decode(hex).map_err(|e| format!("{addr}: {e}"))?;
        if addr.eq_ignore_ascii_case(to) { flash = Some(b) } else { rest.push(b) }
    }
    if flash.as_deref() != Some(code::runtime()?.as_ref()) {
        return Err("код заёмщика в пробе ≠ contracts/out/flash этой сборки".into());
    }
    let mut want: Vec<Vec<u8>> = exec_set::runtime_codes(v).ok_or("версии нет в exec_set")?.iter().map(|b| b.to_vec()).collect();
    want.sort();
    rest.sort();
    if want != rest {
        return Err(format!("коды исполнителя в пробе ({}) ≠ артефактам версии {} ({})", rest.len(), v.label(), want.len()));
    }
    Ok(())
}

/// Т9 flash_sim_<сеть>: каждая запись согласна со своими сырыми ответами узла и с кодом этой сборки.
#[test]
fn flash_sim_records_match_raw() {
    for r in &on_disk() {
        let text = r.text.as_str();
        let s: Summary = serde_json::from_str(text).unwrap();
        let raw = file(&r.dir, "raw_rpc.json");
        let raw = raw.as_array().unwrap();
        let first = |m: &str| raw.iter().find(|e| e["method"] == m).unwrap_or_else(|| panic!("{}: нет {m}", r.dir));
        assert_eq!(hex_u64(&first("eth_chainId")["response"]["result"]), s.chain_id, "{}", r.dir);
        assert_eq!(hex_u64(&first("eth_blockNumber")["response"]["result"]), s.block, "{}", r.dir);
        assert_eq!(Some(s.flash_runtime_sha256.as_str()), code::runtime_sha256(), "{}: запись о другом коде", r.dir);
        // Версия и код исполнителя записи — те, что заёмщик этой сборки развернёт (exec_set.rs; v7 — после решения 584).
        let v = s.executor_version.as_deref().and_then(Version::parse).unwrap_or_else(|| panic!("{}: версия", r.dir));
        assert!(exec_set::matches(v, &s.executor_runtime_sha256), "{}: код исполнителя записи ≠ сборке ({v:?})", r.dir);
        let cases: Vec<Value> = serde_json::from_str::<Value>(text).unwrap()["cases"].as_array().unwrap().clone();
        let mut sims = raw.iter().filter(|e| e["method"] == "eth_simulateV1");
        for (c, parsed) in cases.iter().zip(&s.cases) {
            if c.get("gas").is_none() {
                assert!(!parsed.accepted(), "{}: {} принят без пробы", r.dir, parsed.lender);
                continue;
            }
            let sim = sims.next().unwrap_or_else(|| panic!("{}: нет пробы {}", r.dir, parsed.lender));
            codes_ok(sim, v).unwrap_or_else(|e| panic!("{}: {}: запись не действует — {e}", r.dir, parsed.lender));
            let (ok, done) = derive(sim, parsed.lender.starts_with("aave_v3 "));
            assert_eq!((parsed.ok, parsed.cycle_done, parsed.profit_ok), (ok, done, done), "{}: {}", r.dir, parsed.lender);
            // Запись круга: за пробой кредитора идут пробы-отказы — их сверяет records_cycle_tests.rs.
            for _ in c["refusals"].as_array().into_iter().flatten() {
                assert!(sims.next().is_some(), "{}: нет пробы-отказа {}", r.dir, parsed.lender);
            }
        }
        assert!(sims.next().is_none(), "{}: лишние пробы в raw_rpc.json", r.dir);
    }
}

/// Записи по своему ключу (сеть, код, версия) открывают ворота ровно при принятом кредиторе, и только у принятых
/// кредиторов займ идёт; исполнитель этой версии в сети записи принят своей приёмкой (вторые ворота — deploy.rs).
#[test]
fn records_open_gate_only_for_accepted_lenders() {
    for r in &on_disk() {
        let s: Summary = serde_json::from_str(&r.text).unwrap();
        let v = s.executor_version.as_deref().and_then(Version::parse).unwrap();
        let (chain, sha, texts) = (Some(s.chain_id), code::runtime_sha256(), [r.text.as_str()]);
        let any = s.cases.iter().any(deploy_gate::Case::accepted);
        assert_eq!(deploy_gate::refusal_for(&texts, chain, sha, Some(v)).is_none(), any, "{}", r.dir);
        for c in &s.cases {
            let open = deploy_gate::proven_in(&texts, s.chain_id, sha.unwrap(), v, &c.lender);
            assert_eq!(open, c.accepted(), "{}: {}", r.dir, c.lender);
        }
        let exec = exec_gate::refusal_for(v, chain, live_proof::verdicts_of(v, chain));
        assert!(exec.is_none(), "{}: исполнитель {} в сети {}: {exec:?}", r.dir, v.label(), s.chain_id);
    }
}

/// В2 на настоящей записи: код подмены изменён на байт (у любого адреса) или лишний код — проба не принимается.
#[test]
fn tampered_override_code_is_refused() {
    let r = on_disk().remove(0);
    let s: Summary = serde_json::from_str(&r.text).unwrap();
    let v = s.executor_version.as_deref().and_then(Version::parse).unwrap();
    let raw = file(&r.dir, "raw_rpc.json");
    let sim = raw.as_array().unwrap().iter().find(|e| e["method"] == "eth_simulateV1").unwrap();
    codes_ok(sim, v).unwrap();
    let over = |e: &Value| e["params"][0]["blockStateCalls"][0]["stateOverrides"].as_object().unwrap().clone();
    for addr in over(sim).keys() {
        let mut bad = sim.clone();
        let code = &mut bad["params"][0]["blockStateCalls"][0]["stateOverrides"][addr]["code"];
        *code = Value::String(format!("{}00", code.as_str().unwrap()));
        assert!(codes_ok(&bad, v).is_err(), "{addr}: чужой код принят");
    }
}
