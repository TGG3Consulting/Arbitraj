//! Файл: tests/size_memory_path_642.rs
//! Что делает: сторож решения 642 — памяти подбора на общем пути нет: финальная котировка, предпроверка, продажа, докупка и
//! перегон при off, check и on делают те же вызовы, что без неё. По исходникам:
//! - входы quote_for_size и quote_fills_for_size зовёт только источник подбора кандидата (core/size_point.rs, через методы двери
//!   core/ask.rs price_own_sized и fillable_sized), включает его только core/size_topup.rs; decide_capped предпроверки и refit — прежний источник Plain (кривая как есть, costs::Live);
//! - исполнителей счёта маршрута два; общий вход priced — Direct: enter пуст, run — сам cpu::run;
//! - правило источников active (quote_fills, в том числе продажа) — байт в байт прежнее; by_mode — у отсева и эпохи сигнала;
//! - упоминаний size_memory вне её папки — ровно перечисленные;
//! - порядок шагов памяти: отпечаток и опора короба — общее начало обоих входов, до копии пулов; запись после счёта,
//!   разрешения и чаевые — в конце (сцена tests/size_quote_memory_642.rs повторяет его своими шагами и перестановку не увидит).
//!
//! Тела venue.rs (quote, quote_fills и др.) держит tests/nocex_579_guard.rs, файлы пути сделки — sell_band_guard_521.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: тексты src, sha2, hex.

use std::collections::BTreeMap;
use std::path::Path;

use sha2::{Digest, Sha256};

/// Тело прежнего rfq_active.rs active (общая ветка 1d0a4b7e2, до решения 642).
const ACTIVE: &str = "eed8dd6f70b69e037e146450a40409c8791ac844f4f88c848e9d16c99ae15c5d";
const DEX: &str = "src/venues/bsc_dex";

fn read(rel: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Строки кода (без строк-комментариев), в которых есть `what`, по файлам src.
fn uses(what: &str) -> BTreeMap<String, usize> {
    fn walk(dir: &Path, root: &Path, what: &str, out: &mut BTreeMap<String, usize>) {
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() {
                walk(&f, root, what, out);
            } else if f.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&f).unwrap();
                let code = text.lines().filter(|l| !l.trim_start().starts_with("//"));
                let n = code.filter(|l| l.contains(what)).count();
                if n > 0 {
                    let name = f.strip_prefix(root).unwrap().to_str().unwrap();
                    out.insert(name.replace('\\', "/"), n);
                }
            }
        }
    }
    let (root, mut out) = (Path::new(env!("CARGO_MANIFEST_DIR")), BTreeMap::new());
    walk(&root.join("src"), root, what, &mut out);
    out
}

fn files(list: &[(&str, usize)]) -> BTreeMap<String, usize> {
    list.iter().map(|(f, n)| (f.to_string(), *n)).collect()
}

/// Текст блока `{…}` после первого `head`.
fn block<'a>(text: &'a str, head: &str) -> &'a str {
    let at = text.find(head).unwrap_or_else(|| panic!("нет «{head}»"));
    let open = at + text[at..].find('{').unwrap();
    let mut depth = 0;
    for (i, c) in text[open..].char_indices() {
        depth += match c {
            '{' => 1,
            '}' => -1,
            _ => 0,
        };
        if depth == 0 {
            return &text[open..=open + i];
        }
    }
    panic!("«{head}»: скобка не закрыта")
}

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect()
}

#[test]
fn only_candidate_sizing_enters_the_memory() {
    let (source, topup) = ("src/core/size_source.rs", "src/core/size_topup.rs");
    let venue = format!("{DEX}/venue.rs");
    let (contract, point, door) = ("src/gateway/contract.rs", "src/core/size_point.rs", "src/core/ask.rs");
    for (plain, asked) in [("quote", "price_own_sized("), ("quote_fills", "fillable_sized(")] {
        let name = format!("{plain}_for_size(");
        // Решение 770: площадку спрашивает дверь ask.rs, а её саму — только источник подбора кандидата.
        assert_eq!(uses(&name), files(&[(contract, 1), (door, 1), (&venue, 1)]));
        assert_eq!(uses(asked), files(&[(door, 1), (point, 1)]));
        let default = squeeze(block(&read(contract), &format!("async fn {name}")));
        assert_eq!(default, format!("{{self.{plain}(asset,side,qty).await}}"));
    }
    assert_eq!(uses("decide_from::<WithMemory>"), files(&[(topup, 1)]));
    // Решение 770, П4.3: core/profit.rs зовёт сам себя за следующую валюту продажи, когда у основной нет объёма. Вид источника — тот же K, что
    // выбрал вызывающий, поэтому нового входа в память подбора здесь нет.
    let profit = "src/core/profit.rs";
    assert_eq!(uses("decide_from::<"), files(&[(profit, 1), (source, 1), (topup, 1)]));
    assert_eq!(uses("decide_from::<K>("), files(&[(profit, 1)]));
    let text = read(source);
    let plain = squeeze(block(&text, "pub fn decide_capped("));
    assert_eq!(
        plain,
        "{decide_from::<Plain>(core,d,mode,cap,want,pre,outer_from)}"
    );
    let kind = squeeze(block(&text, "impl Kind for Plain"));
    assert!(kind.ends_with("->CoreCurve<'_>{c}}"), "{kind}");
    let curve = read("src/core/size_curve.rs");
    assert!(block(&curve, "impl CoreCurve<'_>").contains("costs::Live {"));
}

#[test]
fn common_quote_path_counts_as_before() {
    let count = format!("{DEX}/quote/count.rs");
    let at = |f: &str| format!("{DEX}/quote/{f}");
    let (memory, entry) = (at("size_memory/mod.rs"), at("size_memory/entry.rs"));
    let quote = at("mod.rs");
    assert_eq!(uses("impl Count for"), files(&[(&count, 1), (&memory, 1)]));
    let want = files(&[(&count, 1), (&entry, 2), (&quote, 1)]);
    assert_eq!(uses("priced_by"), want);
    let text = read(&count);
    let direct = squeeze(block(&text, "impl Count for Direct"));
    assert!(
        direct.starts_with(
            "{typeSeen=();fnenter(self,_:&Quoting,_:&Quoting,_:&Input,_:bool,_:bool){}"
        ),
        "{direct}"
    );
    assert!(direct.ends_with("{cpu::run(&q.ctx,work)}}"), "{direct}");
    assert_eq!(
        squeeze(block(&text, "pub fn priced(")),
        "{self.priced_by(asset,side,qty,Direct)}"
    );
    let live = squeeze(block(&read(&quote), "pub async fn quote("));
    assert!(
        live.ends_with("self.priced(asset,side,qty).await}"),
        "{live}"
    );
}

#[test]
fn sources_rule_of_sales_is_the_old_one() {
    let rule = read(&format!("{DEX}/rfq_active.rs"));
    let sum = hex::encode(Sha256::digest(block(&rule, "fn active(").as_bytes()));
    assert_eq!(sum, ACTIVE, "active — байт в байт прежний");
    let venue = read(&format!("{DEX}/venue.rs"));
    assert!(block(&venue, "async fn quote_fills(").contains("rfq_active::active("));
    assert_eq!(venue.matches("rfq_active::by_mode(").count(), 2);
    for sieve in ["fn signal_epoch(", "fn rate_bound("] {
        assert!(
            block(&venue, sieve).contains("rfq_active::by_mode("),
            "{sieve}"
        );
    }
}

#[test]
fn memory_is_mentioned_only_where_expected() {
    let mut seen = uses("size_memory");
    seen.retain(|f, _| !f.contains("/size_memory/") && !f.ends_with("_tests.rs"));
    let at = |f: &str| format!("{DEX}/{f}");
    let (quote, venue, rule) = (at("quote/mod.rs"), at("venue.rs"), at("rfq_active.rs"));
    // Имя записи журнала в описании настройки.
    let catalog = "src/settings/catalog/dex_par.rs";
    assert_eq!(
        seen,
        files(&[(&quote, 1), (&venue, 2), (&rule, 2), (catalog, 1)])
    );
    let text = read(&venue);
    assert!(block(&text, "async fn quote_for_size(").contains("size_memory::quote("));
    assert!(block(&text, "async fn quote_fills_for_size(").contains("size_memory::fills("));
    assert!(block(&read(&rule), "fn by_mode(").contains("size_memory::mode("));
}

/// Каждый шаг встречается в тексте один раз и в этом порядке.
fn ordered(text: &str, steps: &[&str]) {
    let at = steps.iter().map(|s| {
        assert_eq!(text.matches(s).count(), 1, "«{s}» — ровно один раз");
        text.find(s)
    });
    assert!(at.is_sorted(), "порядок шагов: {steps:?}");
}

#[test]
fn stamp_comes_before_the_copy_and_memory_wraps_the_count() {
    let memory = read(&format!("{DEX}/quote/size_memory/mod.rs"));
    let entry = read(&format!("{DEX}/quote/size_memory/entry.rs"));
    ordered(&entry, &["fn give(", "begin(&q,", "async fn quote("]);
    for (door, count) in [("quote", "pools(&q,"), ("fills", "depth(&q,")] {
        let door = block(&entry, &format!("async fn {door}("));
        ordered(door, &["give(v, asset, side)", count]);
    }
    ordered(&memory, &["m.answer()", "cpu::run(&q.ctx", "m.settle(q"]);
    // Копия пулов монеты — внутри priced_by, перед выбором маршрута.
    let quote = read(&format!("{DEX}/quote/mod.rs"));
    ordered(&quote, &[".by_pair(coin, usdt)", "self.market_routes("]);
    let routes = read(&format!("{DEX}/quote/market_selection.rs"));
    ordered(
        &routes,
        &[
            "v2_fallback::candidates(",
            "count.enter(",
            "C::run(seen",
            ".finish(q,",
        ],
    );
}
