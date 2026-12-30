//! Файл: tests/sell_band_guard_521.rs
//! Что делает: сторожа решения 521 (Тигран 13.12.2026: путь сделки не трогать вообще):
//! 1. файлы пути сделки (trade_ops, sell*, stuck*, relay*, executor*, precheck*, costs*, price_band, worst, exec_book*)
//!    байт в байт как в списке tests/data/sell_band_521/trade_path_sha256.txt. Перенос в линию 1218 (судья 18.12, Б2):
//!    список построен по этому правилу на дереве b9027b521 — только верхний уровень src/core, без *_tests.rs, без
//!    sell_band*.rs (обработчики ручных кнопок — их держит проверка 2) и relay_probe.rs (решение 526, только кнопка
//!    «Продать и перегнать»); 51 файл, с relay_currency.rs; хэши — из объектов git. Строки хэшей меняются только в
//!    коммитах «Перенос 528» и «Перенос 561» (судья сверяет diff файлов списка с diff fc9b72c48..54d72510f). Решение 591
//!    (разрешение владельца 23.12 — только этой правкой): executor.rs, trade_ops.rs и четыре новых файла buy_bound*;
//!    решение 661 (разрешение владельца 24.12 — в объёме принятого проекта): sell.rs, sell_here_ok.rs, sell_range_run.rs,
//!    sell_next.rs, sell_loop.rs, relay.rs, relay_here.rs, relay_part.rs, relay_part_target.rs, stuck.rs, trade_ops.rs и
//!    два новых файла sell_split.rs, sell_rest.rs; решение 666 (разрешение владельца 25.12 — только Live::fillable): costs_source.rs;
//!    решение 738 (разрешение владельца 28.12 — возврат докупки): costs_source.rs, только Live::ret, и costs_withdraw.rs, top_up_return;
//!    решение 671 (разрешение владельца 25.12 — только повтор продажи после отката в блоке): sell_unsent.rs; и ещё одно его
//!    разрешение 25.12 — новый файл sell_entry.rs (запуск продажи кнопкой в куче, стек); решение 681 (разрешение владельца 25.12 — в объёме взаимного ожидания
//!    возвратов ATS): relay.rs — один повторный выбор выхода, если вывод доказанно не запрашивался; решение 682 (разрешение
//!    владельца 25.12 — в объёме общего стакана возвратов): relay_value.rs, relay_part_target.rs, relay.rs; решение 683 (разрешение
//!    владельца 26.12.2026, «делаем» — сравнить площадки, когда биржа сняла продажу диапазоном исполнения): sell_unsent.rs, exec_book.rs; решение 685 (разрешение
//!    владельца 26.12.2026, «делай» — ждать открытия вывода, закрытого биржей до срока): relay.rs, relay_reserve.rs, executor.rs;
//!    решение 751 (разрешение владельца 28.12.2026: «делай» на вопрос «Разрешаешь менять эти пять файлов и делать правку» — ровно пять,
//!    причина — продаже не хватило обычного стакана биржи): trade_ops.rs (самый полный стакан, цена порога в лимите), relay_part.rs и
//!    relay_part_target.rs (доступная часть — по нему), relay_here.rs (честный текст вместо убытка по части), sell.rs (хронология);
//!    решение 770 (разрешение владельца 29.12.2026, «да» — валюта пары): файлы пакетов — раздел 12.3 проекта multicur-770-design.md,
//!    «было / стало» и причина каждого — docs/notes/multicur-770-guards.md;
//! 2. в src/core пути sell_band:: / sell_band_cmd:: (проверка коридора продажи) встречаются только в обработчиках ручных кнопок и своих файлах;
//!    метод шлюза `.sell_band(` — только в core/ask.rs (решение 770), а его метод двери `.floor_of(` — только в core/sell_band.rs;
//! 3. у 9 бирж решения 521 справочник по-прежнему отдаёт SpotPairState.price_band = None (вход не меняется);
//! 4. полнота списка (Б2, Н9): каждый файл верхнего уровня src/core по правилу п. 1 есть в списке — иначе «новый файл
//!    пути сделки вне сторожа» (src/core/types/executor.rs и другие вложенные — не путь сделки, не проверяются).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: файлы проекта, sha2, hex. Моков нет.

use sha2::{Digest, Sha256};

fn root(rel: &str) -> String {
    format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn trade_path_untouched() {
    let list = std::fs::read_to_string(root("tests/data/sell_band_521/trade_path_sha256.txt")).unwrap();
    let mut n = 0;
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let (want, file) = line.split_once(' ').unwrap();
        let body = std::fs::read(root(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(hex::encode(Sha256::digest(&body)), want, "{file} изменён — путь сделки трогать нельзя (решение 521)");
        n += 1;
    }
    assert!(n >= 40, "список пути сделки неполный: {n}");
}

/// Файлы src/core, где разрешено слово sell_band.
const ALLOWED: &[&str] = &[
    "sell_band.rs",
    "sell_band_cmd.rs",
    "sell_band_walk.rs",
    "manual.rs",
    "manual_halted.rs",
    "balance_sell.rs",
    "sale_price.rs",
    "commands.rs",
    "mod.rs",
];

#[test]
fn sell_band_only_from_buttons() {
    for e in std::fs::read_dir(root("src/core")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        // Тип ответа площадки в двери — не путь ядра sell_band.
        let text = std::fs::read_to_string(&p).unwrap().replace("crate::gateway::sell_band::", "");
        // Свои пути решения 521 (в executor / precheck есть чужое имя tip_sell_band — не о нём).
        if text.contains("sell_band::") || text.contains("sell_band_cmd::") {
            assert!(ALLOWED.contains(&name.as_str()), "src/core/{name}: sell_band вне ручных кнопок");
        }
        // Решение 770: площадку спрашивает дверь ask.rs, а её саму — только sell_band.rs.
        if text.contains(".sell_band(") {
            assert_eq!(name, "ask.rs", "метод шлюза sell_band зовётся из src/core/{name}");
        }
        if text.contains(".floor_of(") {
            assert_eq!(name, "sell_band.rs", "коридор продажи (ask.rs floor_of) зовётся из src/core/{name}");
        }
    }
}

#[test]
fn price_band_none_for_521_venues() {
    for v in ["htx", "okx", "gate", "bitget", "kucoin", "bingx", "phemex", "kraken", "coinex"] {
        let t = std::fs::read_to_string(root(&format!("src/venues/{v}/symbols.rs"))).unwrap();
        assert!(t.contains("price_band: None"), "{v}: SpotPairState.price_band должен быть None");
        assert!(!t.contains("price_band: Some"), "{v}: правило коридора во входе (решение 521 запрещает)");
    }
}

/// Правило списка п. 1 (верхний уровень src/core). Принимает: имя файла. Возвращает: файл пути сделки.
fn on_trade_path(name: &str) -> bool {
    let stem = name.trim_end_matches(".rs");
    let pref = ["sell", "stuck", "relay", "executor", "precheck", "costs", "exec_book"];
    let exact = ["trade_ops", "price_band", "worst"];
    name.ends_with(".rs")
        && !stem.ends_with("_tests")
        && !stem.starts_with("sell_band")
        && stem != "relay_probe"
        && (exact.contains(&stem) || pref.iter().any(|p| stem.starts_with(p)))
}

#[test]
fn trade_path_list_is_complete() {
    let list = std::fs::read_to_string(root("tests/data/sell_band_521/trade_path_sha256.txt")).unwrap();
    let listed: Vec<&str> = list.lines().filter_map(|l| l.split_once(' ').map(|(_, f)| f)).collect();
    for e in std::fs::read_dir(root("src/core")).unwrap() {
        let p = e.unwrap().path();
        if !p.is_file() {
            continue;
        }
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if on_trade_path(&name) {
            let rel = format!("src/core/{name}");
            assert!(listed.contains(&rel.as_str()), "{rel}: новый файл пути сделки вне сторожа (решение 521)");
        }
    }
}
