//! Файл: tests/deal_net_guard_770.rs
//! Что делает: сторож решения 770 (С7) — на путях возврата денег сеть берётся из сделки (cex_net::of_deal: у сделки прежней сборки
//! своё правило), а не из монеты. Сеть монеты вместо неё собирается без ошибки и у новой сделки даёт то же, поэтому нужен сторож:
//! • в файлах возврата нет чтения сети монеты сделки (`asset.chain`);
//! • `Own::Coin` от сети монеты — только в cash_chain.rs of_dir (направление, сделки ещё нет);
//! • правило новой сделки `cex_net::keep` пишет только ledger.rs open.
//!
//! Кто вызывает: cargo test. От чего зависит: guard_770_common (чтение исходников). Моков нет. Настройки: нет.

mod guard_770_common;

use guard_770_common::{check_reading, code, sources};

/// Начала имён файлов ядра, по которым едут деньги закрытой сделки.
const RETURN: [&str; 9] =
    ["cash_accepted", "cash_relay", "cash_return", "coin_group", "manual_cash", "manual_price", "manual_relay", "manual_return", "relay"];

fn returns(rel: &str) -> bool {
    rel.strip_prefix("src/core/").is_some_and(|f| RETURN.iter().any(|p| f.starts_with(p)))
}

/// Нарушения файла: (функция, строка).
fn breaks(rel: &str, text: &str) -> Vec<String> {
    let bad = |t: &str| {
        let coin = t.contains("asset.chain");
        returns(rel) && coin || t.contains("Own::Coin(") && coin || t.contains("cex_net::keep(")
    };
    code(text).iter().filter(|l| bad(&l.text)).map(|l| format!("{rel} {}", l.function)).collect()
}

#[test]
fn return_paths_ask_the_deal() {
    let got: Vec<String> = sources().iter().flat_map(|(rel, text)| breaks(rel, text)).collect();
    assert_eq!(got, ["src/core/cash_chain.rs of_dir", "src/core/ledger.rs open"], "сеть денег сделки — cex_net::of_deal");
}

#[test]
fn guard_sees_a_bypass() {
    check_reading();
    let one = "fn a() {\n    let n = d.direction.asset.chain.clone();\n    // asset.chain\n}\n";
    assert_eq!(breaks("src/core/cash_return_attempt.rs", one), ["src/core/cash_return_attempt.rs a"]);
    assert!(breaks("src/core/chain.rs", one).is_empty());
    let two = "fn b() {\n    let o = Own::Coin(d.direction.asset.chain.as_ref());\n    x.cash_net = super::cex_net::keep(s, &x.direction);\n}\n";
    assert_eq!(breaks("src/core/dust.rs", two).len(), 2);
}
