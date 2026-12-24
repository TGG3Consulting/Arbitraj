//! Файл: tests/order_requests_1223.rs
//! Что делает: сторож правила владельца «перед ордером — ни одного нового запроса и шага» для сборки релиза 1223: в файлах
//! площадки DEX, из которых собраны котировка, сверка, сборка, подпись и отправка сделки, считает места ожидания (`.await`)
//! и сравнивает с живой 2eb9826af (tests/data/order_requests_1223/live_2eb9826af.txt). Больше прежнего — только строкой
//! more.txt: было, стало, файл, место (перед ордером / поиск кругов / фон …), причина. Файл стал меньше — не ошибка.
//!
//! Чего не ловит: рост пачки внутри прежнего запроса и повтор прежнего места чаще (это — счёт запросов на записях:
//! tests/v4native_584_{warm, open}.rs). Путь сделки ядра держат хэши tests/sell_band_guard_521.rs. Таблица по видам пулов и
//! путям — docs/notes/order-requests-1223.md.
//! Кто вызывает: cargo test.
//! От чего зависит: исходники src/venues/{bsc_dex, kyberswap}.

use std::collections::BTreeMap;
use std::path::Path;

const DIRS: [&str; 7] = [
    "bsc_dex/closed",
    "bsc_dex/exec",
    "bsc_dex/quote",
    "bsc_dex/send",
    "bsc_dex/wallet",
    "bsc_dex/pools",
    "kyberswap",
];

/// Мест ожидания в коде файла: без строк-комментариев и без встроенного модуля тестов в конце.
fn waits(text: &str) -> usize {
    let lines: Vec<&str> = text.lines().collect();
    let end = lines
        .windows(2)
        .position(|w| {
            w[0].trim() == "#[cfg(test)]"
                && w[1].starts_with("mod ")
                && w[1].trim_end().ends_with('{')
        })
        .unwrap_or(lines.len());
    lines[..end]
        .iter()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(|l| l.matches(".await").count())
        .sum()
}

fn walk(dir: &Path, out: &mut BTreeMap<String, usize>) {
    for f in std::fs::read_dir(dir).unwrap() {
        let f = f.unwrap().path();
        if f.is_dir() {
            walk(&f, out);
            continue;
        }
        let name = f
            .strip_prefix("src/venues")
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        let test = name
            .split(['/', '_', '.'])
            .any(|w| w == "test" || w == "tests");
        if name.ends_with(".rs") && !test {
            out.insert(name, waits(&std::fs::read_to_string(&f).unwrap()));
        }
    }
}

#[test]
fn no_unexplained_waits_since_live() {
    let live: BTreeMap<&str, usize> = include_str!("data/order_requests_1223/live_2eb9826af.txt")
        .lines()
        .map(|l| l.split_once(' ').unwrap())
        .map(|(n, f)| (f, n.parse().unwrap()))
        .collect();
    let mut more: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for l in include_str!("data/order_requests_1223/more.txt").lines() {
        let p: Vec<&str> = l.split(" | ").collect();
        assert!(
            p.len() == 3 && p.iter().all(|x| !x.trim().is_empty()),
            "строка без места или причины: {l}"
        );
        let h: Vec<&str> = p[0].split(' ').collect();
        assert!(
            more.insert(h[2], (h[0].parse().unwrap(), h[1].parse().unwrap()))
                .is_none(),
            "повтор: {l}"
        );
    }
    let mut now = BTreeMap::new();
    for d in DIRS {
        walk(&Path::new("src/venues").join(d), &mut now);
    }
    assert!(
        live.len() > 700 && now.len() > live.len(),
        "список файлов не прочитан"
    );
    let grown: BTreeMap<&str, (usize, usize)> = now
        .iter()
        .map(|(f, n)| (f.as_str(), (live.get(f.as_str()).copied().unwrap_or(0), *n)))
        .filter(|(_, (was, n))| n > was)
        .collect();
    assert_eq!(
        grown, more,
        "мест ожидания больше, чем в живой 2eb9826af: внести в more.txt с причиной или убрать"
    );
}
