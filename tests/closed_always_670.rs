//! Файл: tests/closed_always_670.rs
//! Что делает: сторож решения 670 по исходникам — «ВСЕГДА ПРОДАЕМ ПОКУПАЕМ НА ДЕКСЕ ЗАКРЫТЫМИ»: обмен Ethereum не может уйти в открытый
//! канал в обход запрета.
//! 1. Подписанные байты адаптер DEX отдаёт в сеть только в местах SENDS; новое место — падение, пока его не разобрали.
//! 2. Оба места, где туда может прийти обмен, проверяют Ethereum раньше, чем выбирают каналы и подписывают.
//! 3. Всё, что зовёт exec/txs.rs, — в списке CALLS: обмен с признаком with_tip (да), подписанная котировка (внутри
//!    hashflow::native_send — по нему txs.rs узнаёт обмен), другая сеть или не обмен вовсе.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// Обмен с with_tip = true.
    Swap,
    /// Подписанная котировка внутри native_send.
    Quote,
    /// Обмен другой сети: файл сам требует её.
    Net(&'static str),
    /// Не обмен: разрешение, размещение, перевод.
    Other,
}

const CALLS: [(&str, What); 20] = [
    ("airswap/trade.rs", What::Quote),
    ("allow/revoke.rs", What::Other),
    ("closed/cycle.rs", What::Swap),
    ("closed/path.rs", What::Swap),
    ("dexalot/trade.rs", What::Quote),
    ("epsilon/trade.rs", What::Quote),
    ("exec/executor/deploy.rs", What::Other),
    ("exec/flash/deploy.rs", What::Other),
    ("exec/module/deploy.rs", What::Other),
    ("exec/swap_send.rs", What::Other),
    ("gladius/settlement.rs", What::Quote),
    ("hanji/execute.rs", What::Net("BASE_MAINNET")),
    ("hashflow/execute.rs", What::Quote),
    ("native_rfq/settlement.rs", What::Quote),
    ("raindex/settlement.rs", What::Quote),
    ("rfq_api/trade.rs", What::Quote),
    ("textile/trade.rs", What::Quote),
    ("tokenlon/settlement.rs", What::Quote),
    ("wallet/transfer.rs", What::Other),
    ("zeroex/trade.rs", What::Quote),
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
        ("exec/txs.rs", "async fn send_with_gas(", "chain == ETHEREUM_MAINNET && (with_tip || matches!(gas_source, GasSource::Tokenlon(_)) || super::super::hashflow::sending())"),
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
fn every_caller_of_the_open_sender_is_known() {
    let all = sources("src/venues/bsc_dex");
    let calls = |code: &str| ["txs::send(", "txs::send_capped(", "txs::send_tipped(", "txs::send_tokenlon("].iter().any(|m| code.contains(m));
    let found: Vec<&str> = all.iter().filter(|(_, c)| calls(c)).map(|(n, _)| n.as_str()).collect();
    assert_eq!(found, CALLS.map(|(n, _)| n), "новый вызов exec/txs.rs: обмен это или нет?");
    for (name, what) in CALLS {
        let code = &all[name];
        match what {
            What::Swap => assert!(code.contains("txs::send_tipped(env, slot, call, true, "), "{name}: обмен без признака"),
            What::Quote if name == "hashflow/execute.rs" => assert!(code.contains("submit(p, &req, dispatch, send)"), "{name}"),
            What::Quote => assert!(code.contains("hashflow::native_send("), "{name}: котировка мимо native_send"),
            What::Net(net) => assert!(code.contains(&format!("chain_id() != Some({net})")), "{name}: сеть не проверена"),
            What::Other => {
                for (i, _) in code.match_indices("txs::send") {
                    let call = code[i..].split(';').next().unwrap();
                    assert!(call.contains("false") && !call.contains("true"), "{name}: не обмен, а с признаком обмена: {call}");
                }
            }
        }
    }
}
