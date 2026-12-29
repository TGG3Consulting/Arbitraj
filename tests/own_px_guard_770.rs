//! Файл: tests/own_px_guard_770.rs
//! Что делает: сторож решения 770 — цена в валюте пары (OwnPx) получается из стакана или котировки, а не из любого числа: иначе в
//! ордер уйдёт цена в валюте сети. И наоборот: цена в валюте сети (UnitPx, UnitBook) получается только в двери, через K. Каждое место рабочего
//! кода, где число или стакан получает такой тип, — строка списка ниже: файл, сколько, почему.
//! Кто вызывает: cargo test.
//! От чего зависит: guard_770_common (чтение исходников). Моков нет.
//! Настройки: нет.

mod guard_770_common;

use std::collections::BTreeMap;

use guard_770_common::{check_reading, code, sources};

const OWN: &str = "OwnPx::new";
const SAME: &str = "Px::same";
const UNIT: &str = "UnitPx::new";
const UNIT_BOOK: &str = "UnitBook::same";
const OWN_BOOK: &str = "OwnBook::new";
const ALL: [&str; 5] = [OWN, SAME, UNIT, UNIT_BOOK, OWN_BOOK];

const PLACES: &[(&str, &str, usize, &str)] = &[
    ("src/core/ask.rs", OWN, 2, "дверь: уровень стакана из памяти рынка"),
    ("src/core/ask.rs", OWN_BOOK, 2, "дверь: стакан из памяти рынка и сырой стакан снимка"),
    ("src/core/ask.rs", SAME, 1, "лимит ордера: берут own, unit без курсов не читают (worst.rs)"),
    ("src/core/ask.rs", UNIT, 1, "дверь: цена пары через K"),
    ("src/core/ask.rs", UNIT_BOOK, 2, "дверь: приведённый стакан снимка; стакан пары к валюте сети"),
    ("src/core/buy_bound_read.rs", OWN, 1, "граница покупки на DEX: валюта сети и есть валюта пары"),
    ("src/core/card.rs", OWN_BOOK, 1, "карточка: показ стакана биржи"),
    ("src/core/costs_types.rs", OWN, 1, "плана денег нет — валюта одна"),
    ("src/core/deep_book_rule.rs", OWN, 1, "цена порога биржи (Remeasure.limit)"),
    ("src/core/gas_buy_plan.rs", OWN, 1, "уровень стакана биржи в валюте пары"),
    ("src/core/proceeds_deal.rs", OWN, 1, "продажа выручки круга за монету сети"),
    ("src/core/sell_split.rs", OWN, 1, "уровень этого стакана; номер уровня вместо цены — пакет П7.2"),
    ("src/core/types/trade.rs", OWN, 1, "цена котировки до перевода"),
    ("src/core/uncapped_replay.rs", OWN, 1, "запись реплея"),
    ("src/core/uncapped_replay.rs", OWN_BOOK, 1, "запись реплея"),
    ("src/core/worst.rs", OWN, 1, "DEX: своя средняя с допуском"),
    ("src/core/worst.rs", SAME, 1, "DEX: пара — к валюте сети, цена одна"),
    ("src/replay/source.rs", OWN, 1, "запись реплея"),
    ("src/replay/source.rs", OWN_BOOK, 1, "запись реплея"),
    ("src/venues/band_sell.rs", OWN, 1, "предел цены самой биржи"),
    ("src/venues/bsc_dex/closed/path.rs", OWN, 1, "цена того же запроса, не дороже цены плана"),
    ("src/venues/bsc_dex/exec/cycle_steps.rs", OWN, 1, "шаг круга DEX ↔ DEX"),
    ("src/venues/bsc_dex/exec/dry_swap.rs", OWN, 1, "сухой обмен: свой запрос адаптера"),
    ("src/venues/kucoin/order_rules.rs", OWN, 1, "проверка пробного ордера по своим правилам"),
];

/// Места одного файла: что → сколько. Типы сами себя не считают.
fn places(rel: &str, text: &str) -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    if rel == "src/core/types/px.rs" {
        return out;
    }
    for line in code(text) {
        for what in ALL {
            // Не `UnitPx::new` и не чужое имя с тем же хвостом; без скобки — тоже место: `.map(OwnPx::new)`.
            let n = line.text.match_indices(what).filter(|(i, _)| {
                let before = line.text[..*i].chars().next_back();
                let after = line.text[i + what.len()..].chars().next();
                let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                !word(before) && !word(after)
            });
            let n = n.count();
            if n > 0 {
                *out.entry((rel.to_string(), what.to_string())).or_default() += n;
            }
        }
    }
    out
}

#[test]
fn every_own_price_has_a_reason() {
    let mut got = BTreeMap::new();
    for (rel, text) in sources() {
        got.append(&mut places(&rel, &text));
    }
    let want: BTreeMap<_, _> = PLACES.iter().map(|(f, w, n, _)| ((f.to_string(), w.to_string()), *n)).collect();
    assert_eq!(got, want, "цена пары из числа: новое место без причины или устаревшая строка");
}

#[test]
fn guard_sees_a_new_place() {
    check_reading();
    let text = "fn a() {\n    let x = OwnPx::new(calc.buy_worst);\n    b.map(OwnPx::new).map(Px::same); // OwnPx::new(1)\n    \
                UnitPx::new(1); MyOwnPx::new(1); OwnPx::newer(1);\n}\n";
    let got: Vec<_> = places("src/core/x.rs", text).into_iter().map(|((_, w), n)| (w, n)).collect();
    assert_eq!(got, [(OWN.to_string(), 2), (SAME.to_string(), 1), (UNIT.to_string(), 1)]);
    let books = "fn b() { let u = UnitBook::same(&b); x.map(OwnBook::new).map(UnitBook::same); }\n";
    let got: Vec<_> = places("src/core/x.rs", books).into_iter().map(|((_, w), n)| (w, n)).collect();
    assert_eq!(got, [(OWN_BOOK.to_string(), 1), (UNIT_BOOK.to_string(), 2)]);
    assert!(places("src/core/types/px.rs", text).is_empty());
}
