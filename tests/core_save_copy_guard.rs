//! Файл: tests/core_save_copy_guard.rs
//! Что делает: сторож решения 587 (критика) — ledger::save вставляет в учёт переданную КОПИЮ сделки. Если сделку в это время
//! правит другая задача (перегон, зачисление, человек, группа), копия стирает её правку: пропадала отметка «вывод принят»,
//! и «Перегнать» отправил бы деньги второй раз. Поэтому каждое место, где сохраняется копия или запись вставляется в учёт
//! целиком, — в таблице ниже с доводом, почему там это безопасно. Новое место роняет тест: либо правка под замком учёта и
//! ledger::save_now (core/ledger_now.rs), либо строка в таблице с доводом.
//! Кто вызывает: cargo test. От чего зависит: исходники src (читает как текст).

use std::collections::BTreeMap;
use std::path::Path;

/// Задача сделки — единственный, кто ведёт открытую сделку; возврата денег у неё ещё нет.
const OWNER: &str = "ведёт задача сделки, частей возврата нет";
/// Кнопка забрала остановленную сделку: шаг под замком, монета занята — другие кнопки отказывают, возврата нет.
const CLAIMED: &str = "сделку и монету держит эта кнопка, частей возврата нет";

/// (файл в src/core, сколько вызовов ledger::save, почему безопасно).
const SAVES: &[(&str, usize, &str)] = &[
    ("closed_term.rs", 1, "как stuck.rs: «Ожидание» ведёт та же задача сделки, частей возврата нет"),
    ("closed_wait.rs", 1, "начало ожидания строителя: как queue_wait.rs — копия задачи сделки сразу после отказа адаптера; «Беру на себя» \
     (closed_take.rs) запись не меняет, только просит; конец ожидания — под замком и save_now"),
    ("credit_rest_park.rs", 1, OWNER),
    ("credit_visible.rs", 1, OWNER),
    ("credit_visible_resume.rs", 1, "алерт снят этой задачей, монету держит она, частей возврата нет"),
    ("executor.rs", 5, OWNER),
    ("fact_wait.rs", 1, OWNER),
    ("manual.rs", 3, "алерт ставит задача сделки; «Продать сейчас» сняла алерт под замком и держит монету"),
    ("manual_halted.rs", 3, CLAIMED),
    ("manual_own/late_ask.rs", 1, CLAIMED),
    ("manual_own/load.rs", 1, "внутри Core::start: задач и команд ещё нет, выясняемые после перезапуска исключены"),
    ("manual_own/stop_late.rs", 1, "остановленная сделка захвачена под замком (шаг «Продажа»): кнопки и сверка её не берут, задачи и частей возврата нет"),
    ("manual_price_exec.rs", 1, CLAIMED),
    ("manual_relay.rs", 4, OWNER),
    ("manual_return.rs", 2, "запись «Беру на себя» снята под замком, монету держит кнопка; вторая сделка — новая"),
    ("manual_sell.rs", 4, OWNER),
    ("partial.rs", 1, OWNER),
    ("proceeds_deal.rs", 1, "новая сделка обмена: её знает только эта задача"),
    ("queue_wait.rs", 1, OWNER),
    ("relay.rs", 5, OWNER),
    ("remain_apply.rs", 1, OWNER),
    ("return_again.rs", 2, OWNER),
    ("return_ours.rs", 1, OWNER),
    ("sell.rs", 4, OWNER),
    ("sell_here_ok.rs", 1, OWNER),
    ("sell_range_run.rs", 2, OWNER),
    ("sell_unsent.rs", 2, OWNER),
    ("stuck.rs", 1, OWNER),
    ("withdraw_closed.rs", 1, "сразу после отказа вывода: копия задачи сделки, частей возврата нет"),
    ("withdraw_closed_wait.rs", 1, "начало ожидания: копия задачи сделки, частей возврата нет; дальше запись берётся из учёта на каждом тике, \
     конец — под замком и save_now"),
    ("withdraw_recovery.rs", 2, "алерт сверки баланса: кнопки по нему отказывают, счёт монеты под замком credit_lock"),
];

/// Вставка записи в учёт целиком: сам ledger::save и новая сделка (ledger.rs), загрузка при запуске (ledger_load.rs).
const INSERTS: &[(&str, usize)] = &[("ledger.rs", 2), ("ledger_load.rs", 1)];

/// Кому можно звать save без имени модуля: сам ledger.rs и загрузка при запуске (задач сделок ещё нет; выясняемую после
/// перезапуска сделку, restart_resolve.rs, кнопки не трогают).
const BARE: &[&str] = &["ledger.rs", "ledger_load.rs"];

/// Исходники src/core без тестов: (путь от src/core, текст без комментариев и пробелов).
fn sources(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, root, out);
            continue;
        }
        let name = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let test = name.ends_with("tests.rs") || name.contains("test_venue") || name.contains("tests/");
        if name.ends_with(".rs") && !test {
            let raw = std::fs::read_to_string(&p).unwrap();
            let code = raw.lines().map(|l| l.split("//").next().unwrap_or_default());
            out.push((name, code.flat_map(|l| l.split_whitespace()).collect::<Vec<_>>().join("")));
        }
    }
}

fn all() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
    let mut out = vec![];
    sources(&root, &root, &mut out);
    assert!(out.len() > 100, "исходники найдены");
    out
}

/// Файлы, где `what` встречается, и сколько раз.
fn count(files: &[(String, String)], what: &str) -> BTreeMap<String, usize> {
    let found = files.iter().map(|(f, t)| (f.clone(), t.matches(what).count()));
    found.filter(|(_, n)| *n > 0).collect()
}

#[test]
fn every_saved_copy_is_explained() {
    let files = all();
    let want: BTreeMap<String, usize> = SAVES.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert!(SAVES.iter().all(|(_, _, why)| !why.is_empty()));
    assert_eq!(
        count(&files, "ledger::save("),
        want,
        "изменилось число мест, где сохраняется КОПИЯ сделки: правку — под замок учёта и ledger::save_now, \
         либо строка в SAVES с доводом, почему сделку тут никто не правит параллельно"
    );
}

#[test]
fn ledger_records_are_inserted_only_by_ledger() {
    let files = all();
    let want: BTreeMap<String, usize> = INSERTS.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    let mut got = count(&files, "inner.deals).insert(");
    // Замок учёта под именем deals — только там, где он взят в этом же файле.
    for (f, t) in files.iter().filter(|(_, t)| t.contains("letmutdeals=lk(&core.inner.deals)")) {
        let n = t.matches(";deals.insert(").count() + t.matches("}deals.insert(").count();
        *got.entry(f.clone()).or_default() += n;
    }
    got.retain(|_, n| *n > 0);
    assert_eq!(got, want, "запись учёта целиком вставляет только ledger: правка полей — под замком");
}

#[test]
fn save_is_not_imported_by_name() {
    for (f, t) in all().iter().filter(|(f, _)| !BARE.contains(&f.as_str())) {
        let named = t.split("useledger::").chain(t.split("super::ledger::")).chain(t.split("core::ledger::")).skip(1);
        for part in named.filter(|p| p.starts_with('{') || p.starts_with("save;") || p.starts_with("saveas")) {
            let list = part.split(['}', ';']).next().unwrap_or_default();
            let names: Vec<&str> = list.trim_start_matches('{').split(',').collect();
            assert!(!names.contains(&"save") && !list.contains("saveas"), "{f}: save по имени — сторож его не увидит");
        }
    }
}
