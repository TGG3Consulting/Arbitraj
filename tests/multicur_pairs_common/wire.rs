//! Файл: tests/multicur_pairs_common/wire.rs
//! Что делает: решение 770, П2.4 — запрос к бирже текстом (строка запроса, заголовки, тело) без того, что меняется от запуска к запуску: порт, подпись,
//! время, номер попытки в своём ID, UUID. Длина таких мест остаётся: ID другого вида или длины виден.
//! Кто вызывает: tests/multicur_order_{bytes,id}_770.rs. От чего зависит: tests/common/lost_reply_619.rs, chrono.

/// Запрос целиком. Принимает: строку запроса с заголовками и тело.
pub fn frame(head: &str, body: &str) -> String {
    let mut out: Vec<String> = head.lines().map(line).collect();
    out.push(format!("тело: {}", mask(&sign(body))));
    out.join("\n")
}

fn line(l: &str) -> String {
    let Some((name, value)) = l.split_once(": ") else {
        return mask(&sign(l));
    };
    let low = name.to_lowercase();
    match low.as_str() {
        "host" => format!("{name}: <адрес>"),
        // signTimestamp у Poloniex — время, а не подпись.
        _ if low.contains("sign") && low != "signtimestamp" => format!("{name}: <подпись {}>", value.chars().count()),
        _ => format!("{name}: {}", mask(value)),
    }
}

/// Подпись в строке запроса или в теле: длина после кодирования разная.
fn sign(text: &str) -> String {
    for key in ["signature=", "Signature="] {
        if let Some(at) = text.find(key) {
            let from = at + key.len();
            let end = text[from..].find(['&', ' ']).map_or(text.len(), |n| from + n);
            return format!("{}<подпись>{}", &text[..from], &text[end..]);
        }
    }
    text.to_string()
}

fn uuid(s: &[char]) -> bool {
    s.len() == 36 && s.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == '-' } else { c.is_ascii_hexdigit() })
}

/// Время, номер попытки и UUID — на их вид и длину.
pub fn mask(text: &str) -> String {
    let now = chrono::Utc::now().timestamp().to_string();
    let s: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < s.len() {
        if s.get(i..i + 36).is_some_and(uuid) {
            out.push_str("<uuid>");
            i += 36;
            continue;
        }
        if !s[i].is_ascii_digit() {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let run: String = s[i..].iter().take_while(|c| c.is_ascii_digit()).collect();
        let tail: String = s[i + run.len()..].iter().take(7).collect();
        // «2026-12-30T10:20:30.123Z», в строке запроса двоеточие — %3A.
        if run.len() == 4 && tail.starts_with('-') && tail.ends_with('T') {
            let n = s[i..].iter().take_while(|c| c.is_ascii_digit() || "-T:.Z%A".contains(**c)).count();
            out.push_str("<день и время>");
            i += n;
            continue;
        }
        let attempt = run.len() == 9 && i > 0 && matches!(s[i - 1], 'b' | 's' | 'w');
        let time = run.len() >= 10 && run[..5] == now[..5];
        out.push_str(&if attempt { "<попытка>".to_string() } else if time { format!("<время {}>", run.len()) } else { run.clone() });
        i += run.len();
    }
    out
}
