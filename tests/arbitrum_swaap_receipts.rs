//! Файл: tests/arbitrum_swaap_receipts.rs
//! Что делает: решение 585 ч. 4 (группа 3, проект newfam §6, запись R4) — на записи своего узла Arbitrum
//! (tests/data/arbitrum_rfq_txs_<дата>/swaap.json, tools/arbitrum_record/rfq_txs.py --which swaap) проверяет допущение
//! venues/bsc_dex/rfq_api/proof.rs: у успешной транзакции с одним событием Swap Vault Swaap (ABI Sourcify 42161
//! 0xd315…6293: Swap(bytes32 indexed poolId, address indexed tokenIn, address indexed tokenOut, uint256 amountIn,
//! uint256 amountOut)) вход amountIn приходит в Vault переводом tokenIn, а выход amountOut уходит из Vault переводом
//! tokenOut — те же суммы, что proof.rs сверяет с переводами кошелька.
//! Кто вызывает: cargo test. До записи — #[ignore]; снятие охраняет tests/record_ignore_guard.rs.
//! От чего зависит: запись tests/data. Моков нет.

use std::path::PathBuf;

use alloy_primitives::{Address, B256, U256, keccak256};
use serde_json::Value;

/// Последняя по имени папка tests/data/arbitrum_rfq_txs_* с файлом name. Паника — записи нет.
pub fn record(name: &str) -> Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("arbitrum_rfq_txs_")))
        .filter(|p| p.join(name).exists())
        .collect();
    dirs.sort();
    let dir = dirs.pop().expect("нет записи: tools/arbitrum_record/rfq_txs.py");
    serde_json::from_str(&std::fs::read_to_string(dir.join(name)).expect("файл записи")).expect("JSON записи")
}

/// Слово данных лога (32 байта) номер i.
fn word(data: &str, i: usize) -> U256 {
    let h = data.trim_start_matches("0x");
    U256::from_str_radix(&h[i * 64..(i + 1) * 64], 16).expect("слово")
}

/// Адрес из темы лога.
fn addr(topic: &Value) -> Address {
    Address::from_word(topic.as_str().and_then(|s| s.parse::<B256>().ok()).expect("тема"))
}

#[test]
#[ignore = "нет записи: tools/arbitrum_record/rfq_txs.py --which swaap (R4)"]
fn swaap_vault_swap_equals_vault_transfers() {
    let rec = record("swaap.json");
    let vault: Address = rec["contract"].as_str().and_then(|s| s.parse().ok()).expect("contract");
    let swap = B256::from(keccak256("Swap(bytes32,address,address,uint256,uint256)"));
    let transfer = B256::from(keccak256("Transfer(address,address,uint256)"));
    let mut checked = 0;
    for tx in rec["txs"].as_array().expect("txs") {
        let r = &tx["receipt"];
        if r["status"].as_str() != Some("0x1") {
            continue;
        }
        let logs = r["logs"].as_array().expect("logs");
        let t0 = |l: &Value| l["topics"][0].as_str().and_then(|s| s.parse::<B256>().ok());
        let at = |l: &Value| l["address"].as_str().and_then(|s| s.parse::<Address>().ok());
        let swaps: Vec<&Value> = logs.iter().filter(|l| at(l) == Some(vault) && t0(l) == Some(swap)).collect();
        let [s] = swaps.as_slice() else { continue };
        let (tin, tout) = (addr(&s["topics"][2]), addr(&s["topics"][3]));
        let data = s["data"].as_str().expect("data");
        let (ain, aout) = (word(data, 0), word(data, 1));
        let moved = |token: Address, to_vault: bool, amount: U256| {
            logs.iter().any(|l| {
                at(l) == Some(token) && t0(l) == Some(transfer) && {
                    let (f, t) = (addr(&l["topics"][1]), addr(&l["topics"][2]));
                    (if to_vault { t == vault } else { f == vault }) && word(l["data"].as_str().unwrap_or("0x"), 0) == amount
                }
            })
        };
        assert!(moved(tin, true, ain), "{}: нет перевода tokenIn в Vault на amountIn", tx["hash"]);
        assert!(moved(tout, false, aout), "{}: нет перевода tokenOut из Vault на amountOut", tx["hash"]);
        checked += 1;
    }
    assert!(checked > 0, "в записи нет успешных транзакций с одним событием Swap Vault");
    println!("Swaap: сверено транзакций с одним Swap — {checked}");
}
