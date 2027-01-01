//! Файл: tests/ask_door_guard_770.rs
//! Что делает: сторож решения 770 — ядро спрашивает площадку о паре только через дверь core/ask.rs. Красный, если:
//! 1. пару для вызова площадки (Pair::new) создаёт файл вне разрешённых: дверь, подписка, адаптеры, сам тип;
//! 2. метод площадки о цене, глубине, коридоре или подписке зовут вне двери и адаптеров. Имена методов двери другие, поэтому
//!    исключения — только одноимённые методы другого: источника расчёта, снимка, моста модулей — по файлу и числу мест;
//! 3. память рынка (best_raw, book_raw, deepest_raw) или проход по стакану (gateway/frozen.rs deepest, walk) зовут мимо двери и
//!    типов OwnBook, UnitBook: тогда не видно, в какой валюте цена. Реплей читает записи — ему можно;
//! 4. снимок, собранный не дверью (View::over), стоит в рабочем коде;
//! 5. Ask::dex_dex (без валют) стоит вне кругов DEX ↔ DEX;
//! 6. for_test стоит в рабочем коде вне самих типов;
//! 7. котировку в валюте пары (price_own, price_own_sized) берёт файл вне списка OWN: прочим дверь отдаёт валюту сети или отказ.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: guard_770_common (чтение исходников). Моков нет.
//! Настройки: нет.

mod guard_770_common;

use std::collections::BTreeMap;

use guard_770_common::{check_reading, code, sources};

const DOOR: &str = "src/core/ask.rs";

/// Кому можно создавать пару, кроме двери и адаптеров.
const PAIRS: [&str; 2] = ["src/core/subscribe_pairs.rs", "src/core/types/cash.rs"];

/// Чтение памяти рынка без валюты в типе.
const RAW: [&str; 3] = ["best_raw", "book_raw", "deepest_raw"];

/// Методы контракта площадки, которые ядро зовёт только через дверь.
const METHODS: [&str; 19] = [
    "quote", "quote_for_size", "quote_fills", "quote_fills_for_size", "quote_snapshot", "quote_rest", "quote_deep",
    "quote_breaks", "quote_local", "quote_after", "rest_book_prerequisite", "rate_bound", "price_band", "sell_band",
    "warm_presell", "signal_epoch", "window_tap", "window_untap", "subscribe_market",
];

/// Одноимённые вызовы не к площадке: файл, метод, сколько, что это.
const SAME_NAME: [(&str, &str, usize, &str); 14] = [
    ("src/api/modules.rs", "quote", 1, "мост модулей"),
    ("src/core/cash_route_final.rs", "quote", 2, "источник расчёта: обёртка Live, площадку спрашивает он (costs_quote.rs, через дверь)"),
    ("src/core/costs.rs", "quote", 1, "источник расчёта"),
    ("src/core/costs_exit.rs", "quote", 1, "источник расчёта"),
    ("src/core/costs_source.rs", "quote", 2, "источник расчёта"),
    ("src/core/return_depth_book.rs", "quote", 3, "снимок внутри снимка «после соседей»"),
    ("src/core/size_point.rs", "quote", 1, "источник расчёта"),
    ("src/core/size_rules.rs", "quote", 1, "источник расчёта"),
    ("src/core/subscribe.rs", "subscribe_market", 1, "сама подписка"),
    ("src/core/market_read.rs", "book_raw", 2, "сам рынок: лучшая и худшая цена — из того же стакана"),
    ("src/gateway/contract.rs", "price_band", 1, "ответ контракта по умолчанию"),
    ("src/gateway/contract.rs", "quote", 2, "ответ контракта по умолчанию"),
    ("src/gateway/contract.rs", "quote_fills", 1, "ответ контракта по умолчанию"),
    ("src/replay/source.rs", "quote", 2, "записанный снимок"),
];

/// Кому нужна котировка в валюте пары: файл, метод, сколько, почему перевод здесь не нужен.
const OWN: [(&str, &str, usize, &str); 12] = [
    ("src/core/cash_route_cost.rs", "price_own", 6, "обмен валют: снимок взят у двери (Ask::view); сумма в валюте пары, переводит сам — по K. Шестой — деньги группы докупки: её просит только подбор, по тому же снимку, окончательный расчёт перед ордером — нет (Wallet::last)"),
    ("src/core/cash_route_sale.rs", "price_own", 1, "выбор валюты продажи на DEX: снимок взят у двери, переводит quote_in в той же строке"),
    ("src/core/cash_route_warm.rs", "price_own", 1, "прогрев разрешений: цена не нужна"),
    ("src/core/return_depth.rs", "price_own", 1, "сколько монет останется нам после соседей: берётся только количество, цену считает sell_quote_unit по курсам сделки"),
    ("src/core/cash_swap/wallet.rs", "price_own", 1, "обмен на кошельке DEX: пара к валюте сети"),
    ("src/core/cash_swap/send.rs", "price_own", 1, "ставка комиссии ордера обмена: сумма в валюте пары"),
    ("src/core/costs_quote.rs", "price_own", 2, "источник расчёта: переводят costs.rs и costs_exit.rs"),
    ("src/core/profit.rs", "price_own", 2, "только исполнимый объём"),
    ("src/core/side_quote.rs", "price_own", 1, "цены сигнала: переводит prices.rs"),
    ("src/core/signal_dex.rs", "price_own", 1, "цены сигнала: переводит prices.rs"),
    ("src/core/size_point.rs", "price_own_sized", 1, "источник расчёта: переводят costs.rs и costs_exit.rs"),
    ("src/core/tip_reprice.rs", "price_own", 1, "котировка соседей к источнику tip_reprice_source.rs"),
    ("src/core/tip_reprice_source.rs", "price_own", 1, "источник расчёта: переводит costs_exit.rs"),
];

/// Сколько раз файл берёт проход по стакану из gateway/frozen.rs: полным именем или в `use` (одной строкой или списком).
fn walks(rel: &str, text: &str) -> usize {
    if ["src/venues/", "src/replay/", "src/gateway/"].iter().any(|d| rel.starts_with(d)) || rel == "src/core/types/px.rs" {
        return 0;
    }
    let all = code(text).iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    let names = |s: &str| {
        // `use …::frozen::*` приносит оба имени сразу.
        if s.contains('*') {
            return 2;
        }
        s.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| ["deepest", "walk"].contains(w)).count()
    };
    all.match_indices("frozen::")
        .map(|(i, m)| {
            let rest = &all[i + m.len()..];
            let end = if rest.starts_with('*') { Some(1) } else if rest.starts_with('{') { rest.find('}') } else { rest.find(|c: char| !c.is_alphanumeric() && c != '_') };
            names(&rest[..end.unwrap_or(rest.len())])
        })
        .sum()
}

/// Метод площадки по имени: `Venue::quote`, со скобкой или без (`.map(Venue::quote)`), и `<T as Venue>::quote`.
fn by_name(text: &str, method: &str) -> usize {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut n = 0;
    for head in ["Venue::", "Venue>::"] {
        for (i, _) in text.match_indices(&format!("{head}{method}")) {
            let after = text[i + head.len() + method.len()..].chars().next();
            // Чужой тип с тем же хвостом (`RawVenue::`) — не контракт.
            n += usize::from(!word(text[..i].chars().next_back()) && !word(after));
        }
    }
    n
}

/// Обходы двери в одном файле: (файл, что, сколько). Адаптеры и дверь не смотрятся.
fn bypass(rel: &str, text: &str) -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    let mut add = |what: &str, n: usize| {
        if n > 0 {
            *out.entry((rel.to_string(), what.to_string())).or_default() += n;
        }
    };
    let (door, venue) = (rel == DOOR, rel.starts_with("src/venues/"));
    add("frozen::", walks(rel, text));
    for line in code(text) {
        let t = &line.text;
        if !door && !venue {
            if !PAIRS.contains(&rel) {
                add("Pair::new", t.matches("Pair::new(").count());
            }
            for m in METHODS {
                add(m, t.matches(&format!(".{m}(")).count() + by_name(t, m));
            }
            for m in ["price_own", "price_own_sized"] {
                add(m, t.matches(&format!(".{m}(")).count() + t.matches(&format!("::{m}")).count());
            }
        }
        if !door && !rel.starts_with("src/replay/") {
            for m in RAW {
                add(m, t.matches(&format!(".{m}(")).count());
            }
            add("View::over", t.matches("View::over(").count());
        }
        if !door && rel != "src/core/cycle_curve.rs" {
            add("Ask::dex_dex", t.matches("Ask::dex_dex(").count());
        }
        if !rel.starts_with("src/core/types/") {
            add("for_test", t.matches("for_test(").count() + t.matches("for_test_coin(").count());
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
        SAME_NAME.iter().chain(&OWN).map(|(f, m, n, _)| ((f.to_string(), m.to_string()), *n)).collect();
    assert_eq!(got, want, "вызов площадки мимо core/ask.rs или устаревшая строка исключений");
}

#[test]
fn guard_sees_a_bypass() {
    check_reading();
    let text = "fn a() {\n    #[cfg(test)]\n    COUNT.with(|c| {\n        c.set(1);\n    });\n    let p = Pair::new(a, c);\n    v.quote_rest(&p, s);\n    \
                Venue::quote(v, &p, s, q);\n    x.unquote(1); // v.quote(1)\n    a.price_own(s, q); a.price(s, q);\n}\nfn b() { Ask::dex_dex(v, a); Pair::for_test(&a, c) }\n\
                fn c() { m.best_raw(v, t); View::over(s); }\nuse crate::gateway::frozen::{\n    QuoteSnapshot,\n    walk,\n};\n";
    let what = |rel: &str| bypass(rel, text).into_iter().map(|((_, w), n)| (w, n)).collect::<Vec<_>>();
    let all = [
        ("Ask::dex_dex", 1),
        ("Pair::new", 1),
        ("View::over", 1),
        ("best_raw", 1),
        ("for_test", 1),
        ("frozen::", 1),
        ("price_own", 1),
        ("quote", 1),
        ("quote_rest", 1),
    ];
    assert_eq!(what("src/core/x.rs"), all.map(|(w, n)| (w.to_string(), n)));
    let venue = [("Ask::dex_dex", 1), ("View::over", 1), ("best_raw", 1), ("for_test", 1)];
    assert_eq!(what("src/venues/x/mod.rs"), venue.map(|(w, n)| (w.to_string(), n)));
    assert_eq!(what(DOOR), [("for_test".to_string(), 1), ("frozen::".to_string(), 1)]);
    let named = "fn a() {\n    <T as Venue>::quote(v, &p); x.map(Venue::quote_rest); RawVenue::quote(r); Venue::quoted(v);\n}\n\
                 use crate::gateway::frozen::*;\n";
    let got: Vec<_> = bypass("src/core/x.rs", named).into_iter().map(|((_, w), n)| (w, n)).collect();
    assert_eq!(got, [("frozen::".to_string(), 2), ("quote".to_string(), 1), ("quote_rest".to_string(), 1)]);
    assert!(!what("src/core/cycle_curve.rs").iter().any(|(w, _)| w == "Ask::dex_dex"));
}
