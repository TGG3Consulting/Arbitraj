//! Файл: tests/sell_split_owner_guard.rs
//! Что делает: сторож решения 661 — часть продажи живёт одним вызовом: Lot собирают только sell_split.rs (отрез) и sell.rs
//! (нижняя цена под пределом части), sell_split::cut зовут только точки «котировка → ордер» и оценка кнопки, в
//! продолжениях продажи (sell_next.rs) части нет, предел части в продолжение не переходит (sell_loop.rs → outside),
//! остаток проверяется рядом с каждым правилом «итог ≥ 0».
//! Кто вызывает: cargo test. От чего зависит: исходники src/core (читает как текст).

/// Исходник без строк-комментариев.
fn code(name: &str) -> String {
    let p = format!("{}/src/core/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(p).unwrap();
    let lines = text.lines().filter(|l| !l.trim_start().starts_with("//"));
    lines.collect::<Vec<_>>().join("\n")
}

/// (файл, сколько раз) — где в src/core встречается текст.
fn found(what: &str) -> Vec<(String, usize)> {
    let dir = format!("{}/src/core", env!("CARGO_MANIFEST_DIR"));
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let name = e.unwrap().file_name().to_string_lossy().to_string();
        if name.ends_with(".rs") {
            let n = code(&name).matches(what).count();
            if n > 0 {
                out.push((name, n));
            }
        }
    }
    out.sort();
    out
}

fn want(list: &[(&str, usize)]) -> Vec<(String, usize)> {
    list.iter().map(|(f, n)| (f.to_string(), *n)).collect()
}

#[test]
fn part_is_decided_only_where_a_quote_leads_to_an_order() {
    let points = [
        ("manual_relay.rs", 1),
        ("sell.rs", 2),
        ("sell_here_ok.rs", 1),
        ("sell_range_run.rs", 2),
    ];
    assert_eq!(found("sell_split::cut("), want(&points));
    assert_eq!(found("Box::new(Lot {"), want(&[("sell.rs", 1), ("sell_split.rs", 1)]));
}

#[test]
fn part_never_enters_a_continuation() {
    assert!(!code("sell_next.rs").contains("Lot"));
    assert!(!code("deal.rs").contains("Lot"));
    let l = code("sell_loop.rs");
    let carry = &l[l.find("fn carry(").unwrap()..];
    assert!(carry.contains("relay_part::outside(job)"));
}

#[test]
fn rest_is_checked_next_to_every_profit_rule() {
    for f in ["sell.rs", "sell_here_ok.rs", "relay.rs", "relay_here.rs", "stuck.rs"] {
        assert!(code(f).contains("sell_rest::ok("), "{f}: остаток не защищён");
    }
}
