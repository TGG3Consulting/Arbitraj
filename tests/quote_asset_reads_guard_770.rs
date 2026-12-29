//! Файл: tests/quote_asset_reads_guard_770.rs
//! Что делает: сторож решения 770 — основная валюта биржи читается в одном месте: settings/venue_quotes.rs. Прямое чтение
//! настройки venue.quote_asset мимо него не увидит список валют биржи. Адаптеры DEX читают свою одну валюту сами (папки
//! списка DEX); остальные места с именем настройки — в списке PLACES с причиной и числом строк.
//! Кто вызывает: cargo test. От чего зависит: guard_770_common (чтение исходников). Моков нет. Настройки: нет.

mod guard_770_common;

use std::collections::BTreeMap;

use guard_770_common::{check_reading, code, sources};

const NAME: &str = "\"venue.quote_asset\"";

/// У DEX валюта одна (С6) — её адаптеры читают настройку сами.
const DEX: [&str; 2] = ["src/venues/bsc_dex/", "src/venues/kyberswap/"];

/// Файл, строк с именем настройки, почему.
const PLACES: [(&str, usize, &str); 8] = [
    ("src/core/cash_sources.rs", 3, "ручной перевод без сделки: решение судьи — не трогать до П5.2"),
    ("src/core/net_cash_migrate.rs", 1, "разовый перенос валюты сети: читает площадку DEX"),
    ("src/core/quote_switch.rs", 1, "имя настройки: смена валюты сбрасывает подписку"),
    ("src/core/rebuild_rule.rs", 1, "имя настройки: смена пересобирает справочник"),
    ("src/core/reconcile.rs", 1, "сверка без сделки: решение судьи — не трогать до П5.2"),
    ("src/core/settlement_pool_test_setup.rs", 3, "настройки теста"),
    ("src/settings/catalog/base.rs", 1, "описание настройки"),
    ("src/settings/venue_quotes.rs", 1, "сама точка чтения"),
];

/// Строки рабочего кода с именем настройки: имя стоит до комментария, код в строке есть.
fn named(text: &str) -> usize {
    let raw: Vec<&str> = text.split('\n').collect();
    let hit = |no: usize| raw[no - 1].find(NAME).is_some_and(|at| !raw[no - 1][..at].contains("//"));
    code(text).iter().filter(|l| !l.text.trim().is_empty() && hit(l.no)).count()
}

#[test]
fn quote_asset_is_read_in_one_place() {
    let mut got = BTreeMap::new();
    for (rel, text) in sources() {
        let n = named(&text);
        if n > 0 && !DEX.iter().any(|d| rel.starts_with(d)) {
            got.insert(rel, n);
        }
    }
    let want: BTreeMap<_, _> = PLACES.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert_eq!(got, want, "чтение venue.quote_asset мимо settings/venue_quotes.rs или устаревшая строка списка");
}

#[test]
fn guard_sees_a_read() {
    check_reading();
    let text = "fn a() {\n    s.text(\"venue.quote_asset\", at); // чтение\n    // \"venue.quote_asset\"\n    s.text(\n        \"venue.quote_asset\",\n        at,\n    );\n}\n\
                #[cfg(test)]\nmod tests {\n    fn b() { s.text(\"venue.quote_asset\", at); }\n}\n";
    assert_eq!(named(text), 2);
}
