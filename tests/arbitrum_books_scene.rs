//! Файл: tests/arbitrum_books_scene.rs
//! Что делает: решение 585 ч. 4 (группа 1, Б1, И2) — непустые книги Clober (фабрики v1.1.0 и v1.0.0), Mangrove и Lighter
//! на записи двух публичных узлов (tools/arbitrum_record/books_scene.py): заявки условного мейкера поставлены обычными
//! функциями протокола внутри eth_simulateV1, рядом — живые заявки. На каждой из 5 сумм обеих сторон:
//! 1. оба узла на одном блоке дали один и тот же ответ целиком;
//! 2. расчёт бота (quote/levels_pricing.rs) = обмену модуля шага: выход, потраченный вход, остатка на модуле нет; где
//!    обмен модуля откатился (меньше шага) — у бота исполнения нет;
//! 3. расчёт = квотеру протокола. Исключение — Mangrove, вход ровно на оффер: читатель сравнивает `<`, ядро `<=`
//!    (MgvReader.sol simulateExecute, MgvOfferTaking.sol execute) — квотер расходится в последних знаках, обмен = расчёту;
//! 4. книга после обмена = pool_after бота: «уровень снят», прочие уровни и другая сторона целы.
//!
//! И «остатка не хватает»: сумма втрое больше книги — расчёт неполный (complete = нет), потрачено не больше книги.
//! Кто вызывает: cargo test. От чего зависит: только запись. Моков нет.
#[path = "books_common/mod.rs"]
mod common;
#[path = "books_common/scene.rs"]
mod scene;

use alloy_primitives::U256;
use arb::venues::bsc_dex::quote::levels_pricing::{after, quote};
use common::{a, big, read};
use scene::{book, calls, list, word};

/// Выход квотера протокола; None — у протокола квотера нет (Lighter).
fn official(which: &str, case: &serde_json::Value) -> Option<U256> {
    let q = calls(case, "quoter").first().copied()?;
    match which {
        "clober" => Some(word(q, 1)),
        _ => Some(list(q, 0, 3).last().map_or(U256::ZERO, |v| v[0])),
    }
}

#[test]
fn bot_math_equals_module_swap_and_protocol_quoter() {
    let rec = read("arbitrum_books_scene_2", "scene.json");
    let scenes = rec["scenes"].as_array().expect("сцены");
    let mut seen = Vec::new();
    for s in scenes {
        let (name, which) = (s["name"].as_str().expect("имя"), s["which"].as_str().expect("вид"));
        let (mut refused, mut removed, mut short) = (0, 0, 0);
        for c in s["cases"].as_array().expect("случаи") {
            assert_eq!(c["node2"], "тот же ответ", "{name}: узлы ответили по-разному");
            let (tin, amount) = (a(&c["token_in"]), big(&c["amount"]));
            let what = format!("{name} {tin} {amount}");
            let b = book(s, &calls(c, "read"));
            let ours = quote(&b, tin, true, amount);
            if let Some(q) = official(which, c) {
                let out = ours.as_ref().map_or(U256::ZERO, |x| x.fill.received);
                let exact = which == "mangrove" && b.sides[b.side(tin).unwrap()].first().is_some_and(|l| l.in_full == amount);
                let near = out.abs_diff(q) * U256::from(1_000_000_000u64) <= out;
                assert!(out == q || (exact && near), "{what}: расчёт {out}, квотер {q}");
            }
            if calls(c, "swap")[0]["status"] != "0x1" {
                assert!(ours.is_none(), "{what}: модуль отказал, расчёт есть");
                refused += 1;
                continue;
            }
            let ours = ours.unwrap_or_else(|| panic!("{what}: модуль исполнил, расчёта нет"));
            let left = calls(c, "balance").iter().map(|x| word(x, 0)).collect::<Vec<_>>();
            assert_eq!((amount - left[0], left[1]), (ours.fill.spent, ours.fill.received), "{what}: обмен модуля");
            assert!(left[2].is_zero() && left[3].is_zero(), "{what}: остаток на модуле");
            let next = after(&b, tin, &ours.fill).expect("книга после");
            assert_eq!(next, book(s, &calls(c, "after")), "{what}: книга после обмена");
            let i = b.side(tin).unwrap();
            removed += usize::from(next.sides[i].len() < b.sides[i].len());
            short += usize::from(!ours.complete);
        }
        println!("{name}: отказов меньше шага {refused}, уровень снят {removed}, остатка не хватило {short}");
        assert!(refused > 0 && removed > 0 && short > 0, "{name}: не все случаи: {refused} {removed} {short}");
        seen.push(which);
    }
    for w in ["clober", "mangrove", "lighter"] {
        assert!(seen.contains(&w), "нет сцены {w}");
    }
}
