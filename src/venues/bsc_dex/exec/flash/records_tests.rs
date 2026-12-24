//! Файл: venues/bsc_dex/exec/flash/records_tests.rs
//! Что делает: решение 579, этап 4 — тесты Т9 проекта 14.1 `flash_sim_<сеть>` на ВСЕХ записях живой симуляции
//! заёмщика FlashCycle в tests/data/flash_v1_<сеть>_live_<дата>_<метка>/ — и вшитых (exec/flash/records.rs RECORDS), и
//! ждущих проверки судьи (в RECORDS их ещё нет, развёртывание они не открывают):
//! итог summary.json выводится заново из сырых ответов узла raw_rpc.json той же записи, без моков:
//! - chain_id и block записи = ответы eth_chainId и eth_blockNumber; flash_runtime_sha256 = код этой сборки
//!   (contracts/out/flash, code.rs); executor_version и executor_runtime_sha256 — код исполнителя этой сборки
//!   (exec_set.rs: v5, v6; v7 — с решением 584);
//! - каждому кредитору с пробой (поле gas) — свой eth_simulateV1 по порядку: ok = вызов flash (второй вызов блока)
//!   без отката, у Aave ещё «чужой займ» (третий) откатился с «callback» (И3); cycle_done = CycleDone заёмщика о займе
//!   этого случая (кредитор, токен, сумма, комиссия) — И1, И7; profit_ok записи = cycle_done (minProfit = 0 в пробе);
//! - код в stateOverrides каждой пробы = код заёмщика и коды исполнителя этой сборки (codes_ok; В2 критики);
//! - принятый кредитор записи — тот, что принимает deploy_gate (одно правило Case::accepted).
//!   Запись снимает scripts/record_flash_sim.py. Подмена кода в настоящей записи должна быть отвергнута.
//!
//! Кто вызывает: cargo test (модуль подключён в exec/flash/mod.rs под cfg(test)).
//! От чего зависит: exec/flash/{records, deploy_gate, code, abi}.rs, serde_json, tests/data записей.
//! Настройки: нет.

use alloy::sol_types::{SolCall, SolEvent};
use alloy_primitives::{B256, Bytes, LogData};
use serde_json::Value;

use super::abi::FlashCycle::{self, CycleDone};
use super::deploy_gate::Summary;
use super::super::executor::code::Version;
use super::super::executor::{deploy_gate as exec_gate, live_proof};
use super::{Kind, Lender, code, deploy_gate, exec_set, records};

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

/// Что делает: JSON файла записи; нет «имя» — сжатый «имя.gz». Принимает: каталог записи (от корня репозитория), имя
/// файла. Ошибок нет (паника теста).
pub(crate) fn file(dir: &str, name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir).join(name);
    let read = std::fs::read(&path).map(|b| serde_json::from_slice(&b));
    let read = read.or_else(|_| {
        let gz = std::fs::File::open(path.with_file_name(format!("{name}.gz")))?;
        Ok::<_, std::io::Error>(serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(gz))))
    });
    read.unwrap_or_else(|e| panic!("{}: {e}", path.display())).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Что делает: hex-число ответа узла. Ошибок нет (паника теста).
fn hex_u64(v: &Value) -> u64 {
    u64::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

/// Что делает: (ok, cycle_done) пробы кредитора записи — из ответа eth_simulateV1. Принимает: пробу, summary.json записи,
/// случай (кредитор, комиссия). cycle_done — CycleDone заёмщика именно этого займа (кредитор и токен — темы, сумма и
/// комиссия — данные); ok — вызов flash без отката, у Aave ещё «чужой займ» откатился текстом «callback» (FlashCycle.sol
/// _enter). Те же признаки пишет коллектор (tools/flash_record/flash_check.py). Ошибки (текст): вызов flash пробы — не о
/// кредиторе, токене или сумме случая (З-3 критики).
pub(crate) fn derive(entry: &Value, sum: &Value, case: &Value) -> Result<(bool, bool), String> {
    let l = Lender::parse(case["lender"].as_str().ok_or("нет кредитора")?)?;
    let calls = &entry["response"]["result"][0]["calls"];
    let sent = &entry["params"][0]["blockStateCalls"][0]["calls"][1];
    let input = alloy_primitives::hex::decode(sent["input"].as_str().ok_or("нет данных flash")?).map_err(|e| e.to_string())?;
    let loan = FlashCycle::flashCall::abi_decode(&input).map_err(|e| e.to_string())?.l;
    let asked = (loan.kind, loan.lender, format!("{:#x}", loan.token), loan.amount.to_string());
    let want = (l.kind as u8, l.address, sum["token"].as_str().unwrap_or_default().to_lowercase(), sum["amount"].as_str().unwrap_or_default().to_string());
    if asked != want {
        return Err(format!("проба о займе {asked:?}, а случай — {want:?}"));
    }
    let main = &calls[1];
    let done = main["logs"].as_array().is_some_and(|logs| {
        logs.iter().any(|lg| {
            let topics: Vec<B256> =
                lg["topics"].as_array().into_iter().flatten().filter_map(|t| t.as_str()?.parse().ok()).collect();
            let data = lg["data"].as_str().and_then(|d| d.parse::<Bytes>().ok()).unwrap_or_default();
            let ours = topics.first() == Some(&CycleDone::SIGNATURE_HASH);
            lg["address"].as_str().zip(sent["to"].as_str()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                && LogData::new(topics, data).filter(|_| ours).and_then(|d| CycleDone::decode_log_data(&d).ok()).is_some_and(|e| {
                    (e.lender, e.token, e.amount) == (loan.lender, loan.token, loan.amount) && case["fee"] == e.fee.to_string()
                })
        })
    });
    let foreign = &calls[2];
    let refused = foreign["status"] == "0x0" && foreign["error"]["message"] == "execution reverted: callback";
    Ok((main["status"] == "0x1" && (l.kind != Kind::AaveV3 || refused), done))
}

/// Что делает: В2 критики этапа 4 — код в stateOverrides пробы: у заёмщика (получатель вызова flash) — код заёмщика
/// этой сборки (code.rs runtime), прочие подменённые коды — коды исполнителя версии записи (exec_set.rs runtime_codes;
/// hex без «0x», перевод строки в конце файла артефакта отброшен при сверке). Ошибки (текст): чего нет или не совпало.
pub(crate) fn codes_ok(entry: &Value, v: Version) -> Result<(), String> {
    let over = entry["params"][0]["blockStateCalls"][0]["stateOverrides"].as_object().ok_or("нет stateOverrides")?;
    let sent = &entry["params"][0]["blockStateCalls"][0]["calls"][1];
    let to = sent["to"].as_str().ok_or("нет вызова flash")?;
    let (mut flash, mut rest) = (None, Vec::new());
    for (addr, o) in over {
        // Чаевые внутри займа: кошельку подставлен ровно баланс натива на них, кода и слотов нет.
        if sent["from"] == addr.as_str() && o.as_object().is_some_and(|m| m.len() == 1) && !sent["value"].is_null() && o["balance"] == sent["value"] {
            continue;
        }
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
        let sum: Value = serde_json::from_str(text).unwrap();
        let cases = sum["cases"].as_array().unwrap();
        let mut sims = raw.iter().filter(|e| e["method"] == "eth_simulateV1");
        for (c, parsed) in cases.iter().zip(&s.cases) {
            if c.get("gas").is_none() {
                assert!(!parsed.accepted(), "{}: {} принят без пробы", r.dir, parsed.lender);
                continue;
            }
            let sim = sims.next().unwrap_or_else(|| panic!("{}: нет пробы {}", r.dir, parsed.lender));
            codes_ok(sim, v).unwrap_or_else(|e| panic!("{}: {}: запись не действует — {e}", r.dir, parsed.lender));
            let (ok, done) = derive(sim, &sum, c).unwrap_or_else(|e| panic!("{}: {}: {e}", r.dir, parsed.lender));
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
        // Вторые ворота (deploy.rs) — приёмка исполнителя (exec/executor/live_record.rs): v6 — BSC и Arbitrum, v7 — Ethereum,
        // BSC и Arbitrum; в прочих сетях заёмщик с этой версией остаётся закрыт и с записью займа.
        let exec = exec_gate::refusal_for(v, chain, live_proof::verdicts_of(v, chain));
        let open = v == Version::V5 || [56, 42161].contains(&s.chain_id) || (v == Version::V7 && s.chain_id == 1);
        assert_eq!(exec.is_none(), open, "{}: исполнитель {} в сети {}: {exec:?}", r.dir, v.label(), s.chain_id);
    }
}
