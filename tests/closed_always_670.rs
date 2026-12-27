//! Файл: tests/closed_always_670.rs
//! Что делает: сторож решения 670 по исходникам — «ВСЕГДА ПРОДАЕМ ПОКУПАЕМ НА ДЕКСЕ ЗАКРЫТЫМИ»: обмен Ethereum не может уйти в открытый
//! канал в обход запрета.
//! 1. Подписанные байты адаптер DEX отдаёт в сеть только в местах SENDS; новое место — падение, пока его не разобрали.
//! 2. Оба места, где туда может прийти обмен, проверяют Ethereum раньше, чем выбирают каналы и подписывают.
//! 3. В открытый канал Ethereum — запрет по умолчанию: проходят только цели из exec/goal.rs open, их список — OPEN; новая цель или новый
//!    вызов exec/txs.rs — падение, пока его не разобрали (CALLS).
//!
//! То же на сцене с открытым каналом — tests/private_{buy_guard, buy_send, cycle}_627.rs, private_sell_670.rs, dexdex_closed_circle_667.rs.
//! Кто вызывает: cargo test. От чего зависит: исходники src/venues. Настроек нет.

use std::collections::BTreeMap;
use std::path::Path;

/// (файл, сколько мест, что уходит).
const SENDS: [(&str, usize, &str); 10] = [
    ("bsc_dex/closed/bundle.rs", 1, "метод строителей"),
    ("bsc_dex/closed/send.rs", 1, "строителям"),
    ("bsc_dex/exec/bundle_send.rs", 2, "бандл свопов BSC; Ethereum отвергнут в начале"),
    ("bsc_dex/exec/txs.rs", 2, "все каналы; обмен Ethereum передан строителям в начале"),
    ("bsc_dex/exec/variant_send.rs", 1, "варианты чаевых BSC — внутри txs.rs"),
    ("bsc_dex/fermi/dispatch.rs", 1, "бандл выбранному строителю, закрыто"),
    ("bsc_dex/send/cancel.rs", 1, "пустая отмена — не обмен"),
    ("bsc_dex/send/ready.rs", 4, "сами методы каналов: сюда приходят только dispatch"),
    ("bsc_dex/send/replace_step.rs", 1, "замещение транзакции, ушедшей через txs.rs"),
    ("kyberswap/node.rs", 1, "KyberSwap в BSC; в Ethereum путь всегда свой (trade_path.rs)"),
];

const MARKS: [&str; 9] = [
    "send::dispatch(", "super::dispatch(", "bundle::dispatch(", "solidly_direct::dispatch(", "send::dispatch_slice(",
    "send::dispatch_variants(", "\"eth_sendRawTransaction\"", "\"eth_sendPrivateTransaction\"", "\"eth_sendBundle\"",
];

/// Цели, которым открыт канал Ethereum, и все остальные (exec/goal.rs).
const OPEN: [&str; 3] = ["Revoke", "Withdraw", "Deploy"];
const SHUT: [&str; 3] = ["Swap", "Quote", "Approve"];

/// (файл, цель, которую он называет).
const CALLS: [(&str, &str); 21] = [
    ("airswap/trade.rs", "Quote"),
    ("allow/revoke.rs", "Revoke"),
    ("closed/cycle.rs", "Swap"),
    ("closed/path.rs", "Swap"),
    ("dexalot/trade.rs", "Quote"),
    ("epsilon/trade.rs", "Quote"),
    ("exec/executor/deploy.rs", "Deploy"),
    ("exec/flash/deploy.rs", "Deploy"),
    ("exec/module/deploy.rs", "Deploy"),
    ("exec/module/reserve.rs", "Withdraw"),
    ("exec/swap_send.rs", "Approve"),
    ("gladius/settlement.rs", "Quote"),
    ("hanji/execute.rs", "Quote"),
    ("hashflow/execute.rs", "Quote"),
    ("native_rfq/settlement.rs", "Quote"),
    ("raindex/settlement.rs", "Quote"),
    ("rfq_api/trade.rs", "Quote"),
    ("textile/trade.rs", "Quote"),
    ("tokenlon/settlement.rs", "Quote"),
    ("wallet/transfer.rs", "Withdraw"),
    ("zeroex/trade.rs", "Quote"),
];

/// Код файлов папки без комментариев и встроенных тестов: имя → строки.
fn sources(dir: &str) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() {
                walk(root, &f, out);
                continue;
            }
            let name = f.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if !name.ends_with(".rs") || name.split(['/', '_', '.']).any(|w| w == "test" || w == "tests") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let inline = |w: &[&str]| w[0].trim() == "#[cfg(test)]" && w[1].starts_with("mod ") && w[1].trim_end().ends_with('{');
            let end = lines.windows(2).position(inline).unwrap_or(lines.len());
            let code: Vec<&str> = lines[..end].iter().filter(|l| !l.trim_start().starts_with("//")).copied().collect();
            out.insert(name, code.join("\n"));
        }
    }
    let (root, mut out) = (Path::new(env!("CARGO_MANIFEST_DIR")).join(dir), BTreeMap::new());
    walk(&root, &root, &mut out);
    out
}

#[test]
fn signed_bytes_leave_only_from_known_places() {
    let mut found = BTreeMap::new();
    for (name, code) in sources("src/venues").iter().filter(|(n, _)| n.starts_with("bsc_dex/") || n.starts_with("kyberswap/")) {
        let n: usize = MARKS.iter().map(|m| code.matches(m).count()).sum();
        if n > 0 {
            found.insert(name.clone(), n);
        }
    }
    let want: BTreeMap<String, usize> = SENDS.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert_eq!(found, want, "новое место отправки: уходит ли оттуда обмен Ethereum? Разобрать и вписать в SENDS");
}

#[test]
fn ethereum_is_checked_before_channels_and_the_signature() {
    let all = sources("src/venues/bsc_dex");
    for (file, head, check) in [
        ("exec/txs.rs", "async fn send_with_gas(", "chain == ETHEREUM_MAINNET && (!goal.open() || super::super::hashflow::sending())"),
        ("exec/bundle_send.rs", "pub async fn send(", "== crate::settings::evm_profiles::ETHEREUM_MAINNET {"),
    ] {
        let code = &all[file];
        let body = &code[code.find(head).unwrap_or_else(|| panic!("{file}: нет {head}"))..];
        let at = |what: &str| body.find(what).unwrap_or_else(|| panic!("{file}: нет {what}"));
        assert!(at(check) < at("send::select("), "{file}: каналы выбраны раньше проверки сети");
    }
    let path = &all["trade_path.rs"];
    assert!(path.contains("!via_kyber || closed_channels::only(&req.venue.0)"), "KyberSwap в Ethereum не берётся");
}

#[test]
fn only_named_goals_may_use_the_open_channel() {
    let code = &sources("src/venues/bsc_dex")["exec/goal.rs"];
    let list = &code[code.find("pub enum Goal {").unwrap()..code.find("impl Goal").unwrap()];
    let goals: Vec<&str> = list.lines().filter_map(|l| l.trim().strip_suffix(',')).collect();
    let mut known: Vec<&str> = SHUT.into_iter().chain(OPEN).collect();
    assert_eq!(goals, known, "новая цель: можно ли ей уйти открытым каналом Ethereum?");
    known.retain(|g| code[code.find("pub fn open").unwrap()..].contains(&format!("Self::{g}")));
    assert_eq!(known, OPEN);
}

#[test]
fn every_caller_of_the_open_sender_names_its_goal() {
    let all = sources("src/venues/bsc_dex");
    let sends = |code: &str| ["txs::send(", "txs::send_capped(", "txs::send_tipped(", "txs::send_tokenlon("].iter().any(|m| code.contains(m));
    let found: Vec<&str> = all.iter().filter(|(_, c)| sends(c)).map(|(n, _)| n.as_str()).collect();
    assert_eq!(found, CALLS.map(|(n, _)| n), "новый вызов exec/txs.rs: какая у него цель?");
    for (name, goal) in CALLS {
        let said: Vec<&str> = all[name].split("Goal::").skip(1).map(|t| t.split(|c: char| !c.is_alphanumeric()).next().unwrap()).collect();
        // Tokenlon цель не называет: у send_tokenlon она одна.
        let want = if name == "tokenlon/settlement.rs" { vec![] } else { vec![goal] };
        assert_eq!(said, want, "{name}");
    }
    assert!(all["exec/txs.rs"].contains("Goal::Quote,\n        Some(keep),\n        GasSource::Tokenlon(measured),"), "цель Tokenlon");
}
