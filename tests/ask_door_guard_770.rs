//! Файл: tests/ask_door_guard_770.rs
//! Что делает: сторож решения 770 — ядро спрашивает площадку о паре только через дверь core/ask.rs. Красный, если:
//! 1. пару для вызова площадки (Pair::new) создаёт файл вне разрешённых: дверь, подписка, адаптеры, сам тип;
//! 2. метод площадки о цене, глубине, коридоре или подписке зовут вне двери и адаптеров. Имена методов двери другие, поэтому
//!    исключения — только одноимённые методы другого: источника расчёта, снимка, моста модулей — по файлу и числу мест;
//! 3. Ask::dex_dex (без валют) стоит вне кругов DEX ↔ DEX;
//! 4. for_test стоит в рабочем коде вне самих типов.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: guard_770_common (чтение исходников). Моков нет.
//! Настройки: нет.

mod guard_770_common;

use std::collections::BTreeMap;

use guard_770_common::{check_reading, code, sources};

const DOOR: &str = "src/core/ask.rs";

/// Кому можно создавать пару, кроме двери и адаптеров.
const PAIRS: [&str; 2] = ["src/core/subscribe.rs", "src/core/types/cash.rs"];

/// Методы контракта площадки, которые ядро зовёт только через дверь.
const METHODS: [&str; 19] = [
    "quote", "quote_for_size", "quote_fills", "quote_fills_for_size", "quote_snapshot", "quote_rest", "quote_deep",
    "quote_breaks", "quote_local", "quote_after", "rest_book_prerequisite", "rate_bound", "price_band", "sell_band",
    "warm_presell", "signal_epoch", "window_tap", "window_untap", "subscribe_market",
];

/// Одноимённые вызовы не к площадке: файл, метод, сколько, что это.
const SAME_NAME: [(&str, &str, usize, &str); 20] = [
    ("src/api/modules.rs", "quote", 1, "мост модулей"),
    ("src/core/costs.rs", "quote", 1, "источник расчёта"),
    ("src/core/costs_exit.rs", "quote", 1, "источник расчёта"),
    ("src/core/costs_quote.rs", "quote", 1, "снимок стороны"),
    ("src/core/costs_source.rs", "quote", 2, "источник расчёта"),
    ("src/core/gas_buy_plan.rs", "quote", 1, "снимок"),
    ("src/core/return_depth.rs", "quote", 1, "снимок"),
    ("src/core/return_depth_book.rs", "quote", 3, "снимок"),
    ("src/core/sale_preview.rs", "quote", 1, "снимок"),
    ("src/core/sieve_side.rs", "quote", 1, "снимок"),
    ("src/core/size_point.rs", "quote", 1, "источник расчёта"),
    ("src/core/size_rules.rs", "quote", 1, "источник расчёта"),
    ("src/core/subscribe.rs", "subscribe_market", 1, "сама подписка"),
    ("src/core/tip_reprice.rs", "quote", 1, "снимок"),
    ("src/core/tip_reprice_source.rs", "quote", 1, "снимок"),
    ("src/core/trade_ops.rs", "quote", 1, "снимок"),
    ("src/gateway/contract.rs", "price_band", 1, "ответ контракта по умолчанию"),
    ("src/gateway/contract.rs", "quote", 2, "ответ контракта по умолчанию"),
    ("src/gateway/contract.rs", "quote_fills", 1, "ответ контракта по умолчанию"),
    ("src/replay/source.rs", "quote", 2, "записанный снимок"),
];

/// Обходы двери в одном файле: (файл, что, сколько). Адаптеры и дверь не смотрятся.
fn bypass(rel: &str, text: &str) -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    let mut add = |what: &str, n: usize| {
        if n > 0 {
            *out.entry((rel.to_string(), what.to_string())).or_default() += n;
        }
    };
    let (door, venue) = (rel == DOOR, rel.starts_with("src/venues/"));
    for line in code(text) {
        let t = &line.text;
        if !door && !venue {
            if !PAIRS.contains(&rel) {
                add("Pair::new", t.matches("Pair::new(").count());
            }
            for m in METHODS {
                add(m, t.matches(&format!(".{m}(")).count() + t.matches(&format!("Venue::{m}(")).count());
            }
        }
        if !door && rel != "src/core/cycle_curve.rs" {
            add("Ask::dex_dex", t.matches("Ask::dex_dex(").count());
        }
        if !rel.starts_with("src/core/types/") {
            add("for_test", t.matches("for_test(").count());
        }
    }
    out
}

#[test]
fn core_asks_venues_only_through_the_door() {
    let mut got = BTreeMap::new();
    for (rel, text) in sources() {
        got.append(&mut bypass(&rel, &text));
    }
    let want: BTreeMap<_, _> =
        SAME_NAME.iter().map(|(f, m, n, _)| ((f.to_string(), m.to_string()), *n)).collect();
    assert_eq!(got, want, "вызов площадки мимо core/ask.rs или устаревшая строка исключений");
}

#[test]
fn guard_sees_a_bypass() {
    check_reading();
    let text = "fn a() {\n    #[cfg(test)]\n    COUNT.with(|c| {\n        c.set(1);\n    });\n    let p = Pair::new(a, c);\n    v.quote_rest(&p, s);\n    \
                Venue::quote(v, &p, s, q);\n    x.unquote(1); // v.quote(1)\n}\nfn b() { Ask::dex_dex(v, a); Pair::for_test(&a, c) }\n";
    let what = |rel: &str| bypass(rel, text).into_iter().map(|((_, w), n)| (w, n)).collect::<Vec<_>>();
    let all = [("Ask::dex_dex", 1), ("Pair::new", 1), ("for_test", 1), ("quote", 1), ("quote_rest", 1)];
    assert_eq!(what("src/core/x.rs"), all.map(|(w, n)| (w.to_string(), n)));
    let venue = [("Ask::dex_dex", 1), ("for_test", 1)];
    assert_eq!(what("src/venues/x/mod.rs"), venue.map(|(w, n)| (w.to_string(), n)));
    assert_eq!(what(DOOR), [("for_test".to_string(), 1)]);
    assert!(!what("src/core/cycle_curve.rs").iter().any(|(w, _)| w == "Ask::dex_dex"));
}
