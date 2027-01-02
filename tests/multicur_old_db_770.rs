//! Файл: tests/multicur_old_db_770.rs
//! Что проверяет: решение 770, П6.1 — возвраты бота в одной валюте прежние байт в байт: записи сделок в базе после каждого шага возврата, ответы
//! на них (резерв, экран, кнопки, тексты, затраты, сеть) и то, чем кончается каждый незаконченный возврат после перезапуска на старой базе.
//! Снимок tests/data/multicur_770/single/old_db.txt снят этим же тестом на сборке до решения 770 (4128f5d27): файл собирается обеими,
//! поэтому состояния заданы текстом записи, а не полями. Время и метки времени в строках закрыты.
//! Проверка механизма, не запись: ядро на настоящей SQLite, площадок в реестре нет, суммы составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/usdt_return_common, arb::core.

mod usdt_return_common;

use std::path::Path;
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_accepted::{mark, new_attempt, unmark};
use arb::core::cash_return_parts::{all, key, put};
use arb::core::cash_return_state::{UsdtReturn, Why, doubt, mark_not_returned, set};
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::deal_return_cost::Relayed;
use arb::core::types::{DexAccountId, VenueId};
use arb::core::{cash_return_hold_view, deal_card, deal_return_cost, deal_text, deposit_warm_busy, drawdown_pending, ledger, manual_cash, manual_outcome, net_hold, unsettled};
use rust_decimal::Decimal;
use usdt_return_common::{dir, doge, start};

const PENDING: &str = r#"{"state":"pending","amount":"83.10","from":"mexc","to":"bingx"}"#;
const LOST: &str = r#"{"state":"not_returned","amount":"83.10","at":"mexc","why":"вывод закрыт"}"#;
const RETRYING: &str = r#"{"state":"retrying","amount":"83.10","from":"mexc","to":"bingx","tries":1,"why":"мало денег"}"#;
const DONE: &str = r#"{"state":"done","amount":"83.10","credited":"82.90","from":"mexc","to":"bingx"}"#;
const DONE_FEE: &str = r#"{"state":"done","amount":"83.10","credited":"82.90","from":"mexc","to":"bingx","sent":"83.05","fee_usd":"0.11"}"#;
const MANUAL: &str = r#"{"state":"manual","amount":"83.10","at":"mexc","to":"bingx","by":"человек"}"#;
const MANUAL_SUM: &str = r#"{"state":"manual","amount":"83.10","at":"mexc","to":"bingx","by":"человек","credited":"82"}"#;
/// Вторая часть — на другой площадке, как у сделки с продажами на двух.
const OTHER: &str = r#"{"state":"retrying","amount":"7.5","from":"bsc_dex","to":"bingx","tries":0,"why":"нет газа"}"#;

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn state(text: &str) -> UsdtReturn {
    serde_json::from_str(text).unwrap()
}

fn deal(id: &str, parts: &[&str]) -> Deal {
    let mut x = doge(id);
    x.step = Step::Closed;
    x.result_usd = Some(Decimal::new(310, 2));
    x.dex_account = Some(DexAccountId("w".into()));
    for p in parts {
        put(&mut x, state(p));
    }
    x
}

/// Даты ISO и метки в миллисекундах — одним словом.
fn masked(text: &str) -> String {
    let (mut out, mut word) = (String::new(), String::new());
    for c in text.chars().chain(['\n']) {
        if c.is_ascii_digit() || matches!(c, '-' | ':' | '.' | 'T' | 'Z' | '+') {
            word.push(c);
            continue;
        }
        let date = word.len() > 18 && word.as_bytes()[4] == b'-' && word.contains('T');
        let ms = word.trim_start_matches(':').len() == 13 && word.trim_start_matches(':').bytes().all(|b| b.is_ascii_digit());
        // День записи итога — нынешний: снимок сделан в другой день.
        let day = word.len() == 10 && word.starts_with("20") && word.as_bytes()[4] == b'-' && word.as_bytes()[7] == b'-';
        out.push_str(if date { "ВРЕМЯ" } else if day { "ДЕНЬ" } else if ms { ":МС" } else { &word });
        word.clear();
        out.push(c);
    }
    out.trim_end().to_string()
}

/// Запись сделки в базе.
async fn row(core: &Core, id: &str) -> String {
    let id = id.to_string();
    let body = core.inner.deps.db.ledger().read(move |c| c.query_row("SELECT body FROM core_state WHERE kind='deal' AND id=?1", [id], |r| r.get::<_, String>(0)));
    masked(&body.await.unwrap())
}

/// Всё, что бот отвечает о возврате сделки.
async fn look(core: &Core, id: &str, what: &str, out: &mut Vec<String>) {
    out.push(format!("{what}: запись {}", row(core, id).await));
    let d = core.inner.deals.lock().unwrap().get(id).cloned().unwrap();
    for r in cash_return_hold_view::rows(core) {
        out.push(format!("{what}: резерв {}", serde_json::to_string(&r).unwrap()));
    }
    for r in manual_cash::usdt_records(core, &d) {
        out.push(format!("{what}: кнопки {}", masked(&serde_json::to_string(&r).unwrap())));
    }
    let keys: Vec<String> = all(&d).into_iter().map(|p| format!("{} {}", key(&d, p.venue()), doubt::token(&d, p.venue()) > 0)).collect();
    out.push(format!("{what}: ключи {keys:?}; карточка «{}»; слова {:?}", deal_card::now(&d), manual_outcome::return_text(core, &d)));
    out.push(format!(
        "{what}: отчёт «{}»; о закрытии {}; строка {:?}",
        arb::report::rows_text::usdt_return(&d), masked(&deal_text::closed(&d, "продано", None)), deal_text::return_line(&d)
    ));
    let busy = deposit_warm_busy::snapshot(core);
    let nets: Vec<_> = ["mexc", "bingx", "bsc_dex"].map(|x| (x, net_hold::holds_net(&d, &v(x)), busy.has(&v(x)))).to_vec();
    out.push(format!(
        "{what}: сеть и занятость {nets:?}; идёт {}; известно {}; без стоимости {}; не вернулось {}; держит {}; дежурному {}",
        deal_return_cost::in_progress(&d), deal_return_cost::known(&d), deal_return_cost::unknown_parts(&d), drawdown_pending::unreturned(&d),
        unsettled::ids(core).contains(&d.id), core.usdt_not_returned().len()
    ));
}

/// Правка сделки в памяти и запись.
async fn edit(core: &Core, id: &str, f: impl FnOnce(&mut Deal)) {
    let d = {
        let mut all = core.inner.deals.lock().unwrap();
        let d = all.get_mut(id).unwrap();
        f(d);
        d.clone()
    };
    ledger::save(core, &d).await;
}

/// Каждое состояние, одно и со второй частью.
async fn states(path: &Path, out: &mut Vec<String>) {
    let (core, _) = start(path, None).await;
    for (i, p) in [PENDING, LOST, RETRYING, DONE, DONE_FEE, MANUAL, MANUAL_SUM].iter().enumerate() {
        for (parts, two) in [(vec![*p], ""), (vec![*p, OTHER], "+2")] {
            let id = format!("s{i}{two}DOGE");
            ledger::save(&core, &deal(&id, &parts)).await;
            look(&core, &id, &id, out).await;
            // Сделка своё показала — в следующих строках её резерва нет.
            edit(&core, &id, |d| (d.usdt_return, d.usdt_return_parts) = (None, vec![])).await;
        }
    }
}

/// Путь части: вывод принят, не вернулся, «Перегнать», снова принят и отклонён, вернулся.
async fn path_of_part(path: &Path, out: &mut Vec<String>) {
    let (core, _) = start(path, None).await;
    let id = "p1DOGE";
    ledger::save(&core, &deal(id, &[PENDING, OTHER])).await;
    let from = v("mexc");
    mark(&core, "p1DOGEu", &from, Decimal::new(8305, 2), Default::default()).await;
    look(&core, id, "принят", out).await;
    mark_not_returned(&core, id, Decimal::new(8310, 2), &from, Why::maybe("ответа площадки нет")).await;
    look(&core, id, "не вернулись", out).await;
    edit(&core, id, |d| {
        new_attempt(d, &from);
        put(d, state(PENDING));
    })
    .await;
    look(&core, id, "перегнать", out).await;
    mark(&core, "p1DOGEm123456", &from, Decimal::new(8310, 2), Default::default()).await;
    unmark(&core, "p1DOGEm123456").await;
    mark_not_returned(&core, id, Decimal::new(8310, 2), &from, Why::unsent("вывод отклонён")).await;
    look(&core, id, "отклонён", out).await;
    edit(&core, id, |d| put(d, state(RETRYING))).await;
    look(&core, id, "ждёт повтора", out).await;
    set(&core, id, state(DONE_FEE), "USDT вернулись").await;
    look(&core, id, "вернулись", out).await;
}

/// Общий возврат группы кусками: первый дошёл, второй — нет, остаток перегнан; у другого — оба дошли; перезапуск посреди кусков.
async fn pieces(path: &Path, out: &mut Vec<String>) {
    use arb::core::cash_return_pieces::{failed, ok, piece_id};
    let (from, home, total) = (v("mexc"), v("bingx"), Decimal::new(8310, 2));
    let part = |sum: &str| PENDING.replace("83.10", sum);
    let came = |sum: i64| Relayed { sent: Decimal::new(sum, 2), credited: Decimal::new(sum - 20, 2), fee_usd: Some(Decimal::new(1, 2)), fee_note: None };
    let group = |id: &str| {
        let mut x = deal(id, &[PENDING]);
        x.group = Some(Box::new(DealGroup::new(id)));
        x
    };
    {
        let (core, _) = start(path, None).await;
        for id in ["g1DOGE", "g2DOGE", "g3DOGE"] {
            ledger::save(&core, &group(id)).await;
        }
        out.push(format!("куски: {} {}", piece_id("g1DOGE", "", 1), piece_id("g1DOGE", "m123456", 2)));
        edit(&core, "g1DOGE", |d| {
            ok(d, (&from, &home), total, Decimal::from(50), &came(5000));
        })
        .await;
        look(&core, "g1DOGE", "кусок 1", out).await;
        mark(&core, "g1DOGEup2", &from, Decimal::new(3310, 2), Default::default()).await;
        look(&core, "g1DOGE", "кусок 2 принят", out).await;
        edit(&core, "g1DOGE", |d| {
            failed(d, &from, total, Why::maybe("кусок 2 не дошёл"), "USDT");
        })
        .await;
        look(&core, "g1DOGE", "кусок 2 не дошёл", out).await;
        edit(&core, "g1DOGE", |d| {
            new_attempt(d, &from);
            put(d, state(&part("33.10")));
            ok(d, (&from, &home), total, Decimal::new(3310, 2), &came(3310));
        })
        .await;
        look(&core, "g1DOGE", "все куски", out).await;
        for id in ["g2DOGE", "g3DOGE"] {
            edit(&core, id, |d| {
                ok(d, (&from, &home), total, Decimal::from(50), &came(5000));
            })
            .await;
        }
        mark(&core, "g3DOGEup2", &from, Decimal::new(3310, 2), Default::default()).await;
    }
    let (core, _) = start(path, None).await;
    settled(&core, &["g2DOGE", "g3DOGE"]).await;
    for id in ["g2DOGE", "g3DOGE"] {
        out.push(format!("куски после перезапуска: {id} {}", row(&core, id).await));
    }
}

/// Ждёт, пока бот решит возвраты этих сделок: «идёт» и «ждёт повтора» он решает в своих задачах.
async fn settled(core: &Core, ids: &[&str]) {
    for id in ids {
        for _ in 0..500 {
            if core.inner.deals.lock().unwrap().get(*id).is_some_and(|d| !deal_return_cost::in_progress(d)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}

/// Перезапуск: что стало с каждым незаконченным возвратом старой базы. Повторы не заданы, площадок нет — бот решает сразу.
async fn restarts(path: &Path, out: &mut Vec<String>) {
    let mut sent = deal("r2DOGE", &[PENDING]);
    {
        let (core, _) = start(path, None).await;
        for x in [deal("r1DOGE", &[PENDING]), deal("r3DOGE", &[LOST]), deal("r4DOGE", &[RETRYING]), deal("r5DOGE", &[DONE, OTHER]), sent.clone()] {
            ledger::save(&core, &x).await;
        }
        mark(&core, "r2DOGEu", &v("mexc"), Decimal::new(8305, 2), Default::default()).await;
        sent = core.inner.deals.lock().unwrap().get("r2DOGE").cloned().unwrap();
        assert_eq!(sent.usdt_accepted.len(), 1);
    }
    let (core, _) = start(path, None).await;
    settled(&core, &["r1DOGE", "r2DOGE", "r3DOGE", "r4DOGE", "r5DOGE"]).await;
    for id in ["r1DOGE", "r2DOGE", "r3DOGE", "r4DOGE", "r5DOGE"] {
        out.push(format!("перезапуск: {id} {}", row(&core, id).await));
    }
    look(&core, "r5DOGE", "после перезапуска", out).await;
}

#[test]
fn single_currency_returns_are_the_same() {
    let run = || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(16 << 20).enable_all().build().unwrap();
        rt.block_on(async {
            let mut out = vec![];
            Box::pin(states(&dir("old-states"), &mut out)).await;
            Box::pin(path_of_part(&dir("old-path"), &mut out)).await;
            Box::pin(restarts(&dir("old-restart"), &mut out)).await;
            Box::pin(pieces(&dir("old-pieces"), &mut out)).await;
            out
        })
    };
    let got = std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap().join().unwrap();
    let got: String = got.iter().map(|l| l.replace('\n', "⏎") + "\n").collect();
    if std::env::var("MULTICUR_770_WRITE").is_ok() {
        println!("@@old_db\n{got}@@");
        return;
    }
    let path = format!("{}/tests/data/multicur_770/single/old_db.txt", env!("CARGO_MANIFEST_DIR"));
    let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    for (i, (a, b)) in got.lines().zip(was.lines()).enumerate() {
        assert_eq!(masked(a), masked(b), "строка {i}");
    }
    assert_eq!(got.lines().count(), was.lines().count());
}
