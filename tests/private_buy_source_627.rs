//! Файл: tests/private_buy_source_627.rs
//! Что делает: сторож решения 627 по исходникам — в функциях, которые собирают и отправляют обмен, решение 627 поменяло
//! только сам вызов отправки. Тело функции с прежним вызовом на месте нового обязано совпасть с базой (отпечаток
//! keccak-256): сборка, разрешения, пробы и порядок шагов у BSC, Base, Arbitrum и Ethereum прежние. Что новый вызов у BSC
//! шлёт те же байты, проверяет tests/private_buy_guard_627.rs.
//! База: executor/trade.rs — 550614dd6; swap_send.rs — 628 (тело с пределом чаевых LunarBase tip_gate::LIMIT), вызов прежний.
//! Более поздние правки названы поимённо в EDITS: стало, было, почему обмен от них прежний. Каждая обязана стоять в функции ровно один раз; с ними,
//! вставленными обратно, тело обязано совпасть с той же базой 550614dd6 — новый отпечаток не нужен, и ничего сверх названного не изменилось.
//! Новая правка этих функций — строка в EDITS, почему покупка и обычная продажа от неё не меняются.
//! Кто вызывает: cargo test. От чего зависит: исходники src/. Настроек нет.

use alloy_primitives::{hex, keccak256};

const TRADE: &str = "src/venues/bsc_dex/exec/executor/trade.rs";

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
        TRADE,
        "pub async fn trade(",
        "super::super::super::closed::path::submit(env, &slot, (executor, c.data(), value), None, cap, (&req, &sc))",
        "txs::send_capped(env, &slot, (executor, c.data(), value), true, None, cap)",
        "1187057c6b0ff464de7142b354d25d3967f03a7019e89c50a8bc41ca87bed84d",
    ),
];

/// Названные правки: (файл, стало, было, почему обмен прежний). Все — решение 770.
const EDITS: [(&str, &str, &str, &str); 5] = [
    (
        TRADE,
        "    let qa = q\n        .tokens\n        .cash_label(ctx)\n",
        "    let qa = ctx\n        .text(\"venue.quote_asset\")\n",
        "П4.3: подпись расчётной монеты; у обычной сделки — та же настройка тем же чтением (tokens_convert.rs), другая — только у продажи за валюту возврата",
    ),
    (
        TRADE,
        "    // Решение 770: продажа за другую валюту — тот бюджет всё равно в валюте сети: с ней сверяется расчётная монета площадки, а не валюта продажи.\n    \
         let other = q.tokens.other_cash().then(|| ctx.text(\"venue.quote_asset\").ok());\n",
        "",
        "П4.4: покупка и обычная продажа — other_cash() = нет: настройка не читается, значение None",
    ),
    (
        TRADE,
        "        let home = other.as_ref().map_or(Some(qa.as_str()), Option::as_deref);\n        \
         if home.is_none() || net_cash.as_deref() != home { return None; }\n",
        "        if net_cash.as_deref() != Some(qa.as_str()) { return None; }\n",
        "П4.4: other = None — home это qa: то же сравнение; решает только, платить ли чаевые, а не путь отправки",
    ),
    (
        TRADE,
        "Gross::Sell { proceeds, rate } = budget",
        "Gross::Sell { proceeds } = budget",
        "П4.4: ветка продажи бюджета; курс выхода у продажи за валюту сети — 1",
    ),
    (
        TRADE,
        "proceeds.checked_sub(got.checked_mul(rate)?)?.max",
        "proceeds.checked_sub(got)?.max",
        "П4.4: та же ветка; умножение на 1 выход не меняет",
    ),
];

/// Чего правки 770 касаться не могут: ветка покупки бюджета и всё от бюджета до вызова отправки.
const KEPT: [&str; 2] = [
    "            Side::Buy => {\n                let cost = super::super::super::num::to_decimal(c.amount_in,decs.1)?;\n                \
     if got < req.qty {return None;}\n                budget = budget.after_buy(cost)?;\n            }\n",
    "    let submit = crate::gateway::tip_budget::scope(budget,submit);\n    \
     let submit = crate::venues::bsc_dex::send::tip_variants::with_trade(&req,&sc,submit);\n    let d = submit.await",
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
        let mut now = body(&std::fs::read_to_string(path).unwrap(), head);
        assert_eq!(now.matches(new).count(), 1, "{file}: вызов отправки не один");
        for (_, new, old, why) in EDITS.iter().filter(|e| e.0 == file) {
            assert_eq!(now.matches(new).count(), 1, "{file}: названной правки нет или она не одна — {why}");
            now = now.replace(new, old);
        }
        assert_eq!(hex::encode(keccak256(now.replace(new, old))), print, "{file} {head}: изменилось не только место отправки");
    }
}

/// Покупка: ветка её бюджета и отправка закрытым путём — те же строки; названные правки их не задевают.
#[test]
fn named_edits_do_not_touch_the_buy_or_the_sending() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(TRADE);
    let now = body(&std::fs::read_to_string(path).unwrap(), "pub async fn trade(");
    for kept in KEPT.iter().chain([&CHANGED[1].2]) {
        assert_eq!(now.matches(kept).count(), 1, "{kept}");
        assert!(EDITS.iter().all(|e| !e.1.contains(kept) && !e.2.contains(kept)), "{kept}");
    }
}
