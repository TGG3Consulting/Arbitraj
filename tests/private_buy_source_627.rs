//! Файл: tests/private_buy_source_627.rs
//! Что делает: сторож решения 627 по исходникам — в функциях, которые собирают и отправляют обмен, решение 627 поменяло
//! только сам вызов отправки. Тело функции с прежним вызовом на месте нового обязано совпасть с базой (отпечаток
//! keccak-256): сборка, разрешения, пробы и порядок шагов у BSC, Base, Arbitrum и Ethereum прежние. Что новый вызов у BSC
//! шлёт те же байты, проверяет tests/private_buy_guard_627.rs.
//! База: executor/trade.rs — 550614dd6; swap_send.rs — 628 (тело с пределом чаевых LunarBase tip_gate::LIMIT), вызов прежний.
//! executor/trade.rs, решение 770 (П4.3): подпись расчётной монеты берётся у токенов сделки (tokens_convert.rs cash_label), а не прямо из venue.quote_asset. У обычной сделки
//! это та же настройка тем же чтением; другая подпись — только у продажи за валюту возврата. Байты вызова, порядок шагов и запросы прежние во всех сетях.
//! Другая правка этих функций — новый отпечаток и строка в CHANGED, почему BSC от неё не меняется.
//! Кто вызывает: cargo test. От чего зависит: исходники src/. Настроек нет.

use alloy_primitives::{hex, keccak256};

/// (файл, начало функции, новый вызов, прежний вызов, отпечаток прежнего тела).
const CHANGED: [(&str, &str, &str, &str, &str); 2] = [
    (
        "src/venues/bsc_dex/exec/swap_send.rs",
        "pub(super) async fn send_swap(",
        "super::super::closed::path::submit(env, slot, (p.router, data, p.value()), Some(guard), None, trade)",
        "txs::send(env, slot, p.router, data, p.value(), true, Some(guard))",
        "2cf43906eab370f7ab88bf1cb3962a699a191c50928634304d05600e91a926f7",
    ),
    (
        "src/venues/bsc_dex/exec/executor/trade.rs",
        "pub async fn trade(",
        "super::super::super::closed::path::submit(env, &slot, (executor, c.data(), value), None, cap, (&req, &sc))",
        "txs::send_capped(env, &slot, (executor, c.data(), value), true, None, cap)",
        "b5a09ad9b53d806d3a574b00241f3a0600b84c0946f15488470f6cc26df8910d",
    ),
];

/// Тело функции: от строки объявления до первой строки «}».
fn body(text: &str, head: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.iter().position(|l| l.starts_with(head)).unwrap_or_else(|| panic!("нет функции {head}"));
    let len = lines[from..].iter().position(|l| *l == "}").unwrap();
    lines[from..=from + len].join("\n")
}

#[test]
fn only_the_sending_call_has_changed() {
    for (file, head, new, old, print) in CHANGED {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        let now = body(&std::fs::read_to_string(path).unwrap(), head);
        assert_eq!(now.matches(new).count(), 1, "{file}: вызов отправки не один");
        assert_eq!(hex::encode(keccak256(now.replace(new, old))), print, "{file} {head}: изменилось не только место отправки");
    }
}
