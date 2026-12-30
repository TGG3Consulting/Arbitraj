//! Файл: tests/return_state_guard_770.rs
//! Что делает: сторож решения 770 (О8) — состояние возврата выручки (UsdtReturn) вне его дома читают только функциями состояния
//! (core/cash_return_state/converting.rs: in_progress, holding, finished, human, can_press, label, way, moving). `matches!`, `if let` и `match` по
//! вариантам в чужом файле молча пропустили бы новое состояние — так «закрыта» ушло бы человеку до конца обмена валют.
//! Красный, если:
//! 1. вариант состояния (`UsdtReturn::Pending` и другие) или псевдоним типа (`UsdtReturn as U`, `type X = UsdtReturn`, `UsdtReturn::*`) стоит вне HOME;
//! 2. в файле из HOME, где состояние разбирают, есть ветка «всё остальное» (`_ =>`) или `matches!` по нему.
//!
//! Имя типа в подписи, вызов функции (`UsdtReturn::start`) и `CostKind::UsdtReturn` — не нарушение.
//! Кто вызывает: cargo test. От чего зависит: guard_770_common (чтение исходников). Моков нет. Настройки: нет.

mod guard_770_common;

use guard_770_common::{Line, check_reading, code, sources};

const NAME: &str = "UsdtReturn";

/// Дом состояния: где варианты можно называть, и почему.
const HOME: [(&str, &str); 6] = [
    ("src/core/cash_return_state.rs", "само состояние"),
    ("src/core/cash_return_state/", "переходы после перезапуска, «мог уйти», функции состояния"),
    ("src/core/cash_accepted.rs", "вывод принят — запись части, которая идёт"),
    ("src/core/cash_return_parts.rs", "запись состояния в сделку"),
    ("src/core/cash_return_pieces.rs", "куски общего возврата"),
    ("src/core/deal_return_cost.rs", "затраты по состояниям"),
];

fn home(rel: &str) -> bool {
    HOME.iter().any(|(f, _)| rel == *f || (f.ends_with('/') && rel.starts_with(f)))
}

/// Нарушения п. 1 в тексте файла: (строка, что стоит).
fn outside(lines: &[Line]) -> Vec<(usize, String)> {
    let mut out = vec![];
    for l in lines {
        for (i, _) in l.text.match_indices(NAME) {
            let (before, after) = (&l.text[..i], l.text[i + NAME.len()..].trim_start());
            let word = |c: char| c.is_alphanumeric() || c == '_';
            if before.ends_with(word) || after.starts_with(word) && !after.starts_with("as ") || before.ends_with("CostKind::") {
                continue;
            }
            let variant = after.strip_prefix("::").is_some_and(|x| x.trim_start().starts_with(|c: char| c.is_uppercase() || c == '*' || c == '{'));
            let alias = after.starts_with("as ") || (before.trim_start().starts_with("type ") || before.contains(" type ")) && before.contains('=');
            if variant || alias {
                out.push((l.no, l.text.trim().to_string()));
            }
        }
    }
    out
}

/// Нарушения п. 2: `_ =>` в разборе, где есть варианты состояния, и `matches!` с ними. Разбор — строки от `match` до той же вложенности скобок.
fn careless(text: &str) -> Vec<(usize, String)> {
    let lines = code(text);
    let named = |s: &str| s.contains("UsdtReturn::") || s.contains("Self::Pending") || s.contains("Self::NotReturned") || s.contains("Self::Converting");
    let mut out = vec![];
    for (i, l) in lines.iter().enumerate() {
        if let Some(at) = l.text.find("matches!(") {
            let body = until_closed(&lines[i..], at + "matches!".len(), '(', ')');
            if named(&body.0) {
                out.push((l.no, l.text.trim().to_string()));
            }
        }
        if let Some(at) = l.text.find("match ")
            && let Some(open) = lines[i..].iter().position(|x| x.text.contains('{'))
        {
            let from = if open == 0 { l.text[at..].find('{').map_or(0, |n| at + n) } else { lines[i + open].text.find('{').unwrap() };
            let (body, _) = until_closed(&lines[i + open..], from, '{', '}');
            if named(&body) {
                out.extend(any_arm(&body).then(|| (l.no, l.text.trim().to_string())));
            }
        }
    }
    out
}

/// Есть ли ветка `_ =>` на верхнем уровне разбора. Ветки вложенных разборов — не её.
fn any_arm(body: &str) -> bool {
    let mut depth = 0i32;
    let mut rest = String::new();
    for c in body.chars() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            _ if depth == 1 => rest.push(c),
            _ => {}
        }
    }
    rest.split(['\n', ',']).any(|x| {
        let x = x.trim_start();
        x.strip_prefix('_').is_some_and(|t| t.trim_start().starts_with("=>") || t.trim_start().starts_with("if "))
    })
}

/// Текст от скобки `open` в столбце `from` первой строки до её пары. Возвращает: (текст, закрылась ли).
fn until_closed(lines: &[Line], from: usize, open: char, close: char) -> (String, bool) {
    let (mut out, mut depth) = (String::new(), 0i32);
    for (i, l) in lines.iter().enumerate() {
        for c in l.text.chars().skip(if i == 0 { l.text[..from].chars().count() } else { 0 }) {
            depth += i32::from(c == open) - i32::from(c == close);
            out.push(c);
            if depth == 0 && c == close {
                return (out, true);
            }
        }
        out.push('\n');
    }
    (out, false)
}

#[test]
fn state_is_read_by_its_functions() {
    let mut bad = vec![];
    let mut homes = std::collections::BTreeSet::new();
    for (rel, text) in sources() {
        if home(&rel) {
            homes.insert(rel.clone());
            bad.extend(careless(&text).into_iter().map(|(no, l)| format!("{rel}:{no}: разбор без имени каждого состояния: {l}")));
        } else {
            bad.extend(outside(&code(&text)).into_iter().map(|(no, l)| format!("{rel}:{no}: {l}")));
        }
    }
    assert!(bad.is_empty(), "состояние возврата читайте функциями core/cash_return_state/converting.rs:\n{}", bad.join("\n"));
    for (f, _) in HOME {
        assert!(homes.iter().any(|h| h == f || h.starts_with(f)), "{f}: такого файла нет — уберите строку");
    }
}

/// Сторож видит каждую форму обхода и не путает её с дозволенным.
#[test]
fn guard_sees_every_form() {
    check_reading();
    let found = |t: &str| outside(&code(&format!("fn a() {{\n{t}\n}}\n"))).len();
    for t in [
        "let x = matches!(p, UsdtReturn::Pending { .. });",
        "if let UsdtReturn::NotReturned { at, .. } = p {}",
        "let Some(UsdtReturn::Retrying { .. }) = p else { return };",
        "match p { st::UsdtReturn::Done { .. } => 1, _ => 0 };",
        "use super::cash_return_state::UsdtReturn as U;",
        "use super::cash_return_state::{doubt, UsdtReturn as U};",
        "type R = super::UsdtReturn;",
        "use super::UsdtReturn::*;",
        "use super::UsdtReturn::{Done, Manual};",
        "put(d, UsdtReturn::Manual { amount });",
    ] {
        assert_eq!(found(t), 1, "{t}");
    }
    for t in ["fn b(p: &UsdtReturn) -> bool { p.finished() }", "put(d, UsdtReturn::start(a, s, t, None));", "CostKind::UsdtReturn => 1,", "let v: Vec<UsdtReturn> = vec![];", "x.map(UsdtReturn::way)"] {
        assert_eq!(found(t), 0, "{t}");
    }
    let bad = |t: &str| careless(&format!("fn a() {{\n{t}\n}}\n")).len();
    assert_eq!(bad("match p {\n    UsdtReturn::Done { .. } => 1,\n    _ => 0,\n}"), 1);
    assert_eq!(bad("match p {\n    UsdtReturn::Done { .. } => 1,\n    _ if x => 0,\n}"), 1);
    assert_eq!(bad("let a = matches!(\n    p,\n    UsdtReturn::Done { .. }\n);"), 1);
    assert_eq!(bad("match p {\n    UsdtReturn::Done { .. } => match n {\n        1 => 1,\n        _ => 2,\n    },\n    UsdtReturn::Pending { .. } => 0,\n}"), 0);
    assert_eq!(bad("match n {\n    1 => 1,\n    _ => 2,\n}"), 0);
}
