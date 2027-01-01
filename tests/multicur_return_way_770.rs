//! Файл: tests/multicur_return_way_770.rs
//! Что проверяет: решение 770, П6.4, часть А — часть возврата едет в своей валюте: USDC — как USDC, своим адресом и сетью; валюту убрали из списка после покупки — едет всё
//! равно; два вывода, которых биржа не отличит, — по одному, но номер первого есть — второй сразу; деньги одной части другая не тратит; база не приняла запись — вывода нет;
//! возврат выключен — не отправляется ничего.
//! Проверка механизма, не запись: суммы и ответы бирж составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_way,multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod multicur_way_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_return_hold::held;
use arb::core::cash_return_state::{self as st, UsdtReturn};
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::Goes;
use arb::core::types::*;
use arb::core::{Core, cash_return_retry, ledger};
use arb::settings::scope::Scope;
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, usdc, way};
use multicur_net_common::{ETHEREUM, big};
use multicur_way_common::{Say, Tills, of, stand, state, until};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

/// Сделка BingX → MEXC, продано на MEXC за `sums` (валюта, сумма), ещё не закрыта.
async fn sold(core: &Core, id: &str, sums: &[(&str, &str)]) -> Deal {
    let mut x = deal(id, way(Some(ETHEREUM.chain()), "bingx", "mexc"), vec![]);
    (x.step, x.at, x.invested) = (Step::Selling, v("mexc"), d("1"));
    for (cur, sum) in sums {
        let cash = if *cur == "USDT" { Cash::Base } else { Cash::Named((*cur).into()) };
        arb::core::proceeds_ledger::add(core, &mut x, &v("mexc"), &cash, d(sum)).await;
        x.sells.push(fill("mexc", &x.direction.asset, cash, Side::Sell, "1", sum, &[]));
    }
    x
}

async fn close(core: &Core, mut x: Deal) {
    ledger::save(core, &x).await;
    ledger::finish(core, &mut x, Step::Closed, "продано").await;
}

/// Закрытая сделка, чьи части на MEXC ждут повтора: (номер, валюта, сумма).
async fn waiting(core: &Core, id: &str, parts: &[(Option<u32>, &str, &str)]) {
    let mut sums = vec![];
    for (_, cur, sum) in parts {
        sums.push((*cur, *sum));
    }
    let mut x = sold(core, id, &sums).await;
    x.step = Step::Closed;
    let mut all = parts.iter().map(|(no, cur, sum)| UsdtReturn::Retrying {
        amount: d(sum), from: v("mexc"), to: v("bingx"), tries: 0, why: "составлено".into(), cur: Some((*cur).into()), no: *no,
    });
    x.usdt_return = all.next();
    x.usdt_return_parts = all.collect();
    ledger::save(core, &x).await;
}

fn back(s: &UsdtReturn) -> bool {
    matches!(s, UsdtReturn::Done { .. })
}

fn why(s: &UsdtReturn) -> String {
    match s {
        UsdtReturn::Retrying { why, .. } | UsdtReturn::NotReturned { why, .. } => why.clone(),
        _ => String::new(),
    }
}

/// Не отправлено ничего лишнего: ждём дольше паузы повтора.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

fn row(cur: &str, sum: &str) -> (String, String, String, Decimal) {
    ("mexc".into(), cur.into(), "ETH".into(), d(sum))
}

fn rich(tills: &Tills) {
    tills.put("mexc", "USDT", "1000");
    tills.put("mexc", "USDC", "1000");
}

/// Две валюты одной биржи — два вывода, каждый в своей валюте, с её адресом; обе части вернулись, и тексты называют валюту.
#[test]
fn every_currency_goes_as_itself() {
    big(async {
        let (core, tills) = stand("770-way-two").await;
        rich(&tills);
        close(&core, sold(&core, "a1", &[("USDC", "40"), ("USDT", "60")]).await).await;
        until("вернулись", &core, || back(&state(&core, "a1", None)) && back(&state(&core, "a1", Some(2)))).await;
        let mut sent = tills.sent();
        sent.sort();
        assert_eq!(sent, [row("USDC", "40"), row("USDT", "60")]);
        let token = tills.st().sent.iter().find(|(_, r)| r.asset.ticker == "USDC").unwrap().1.asset.contract;
        assert!(token.is_some() && token == usdc(&core).contract, "адрес USDC, а не USDT");
        let UsdtReturn::Done { cur, credited, .. } = state(&core, "a1", Some(2)) else { unreachable!() };
        assert_eq!((cur.as_deref(), credited), (Some("USDC"), d("40")));
        let told = of(&core, "a1").timeline;
        assert!(told.iter().any(|(_, t)| t.starts_with("USDC вернулись: 40 mexc → bingx")), "{told:?}");
        assert!(told.iter().any(|(_, t)| t.starts_with("USDT вернулись: 60 mexc → bingx")), "{told:?}");
        assert_eq!(held(&core, &v("mexc"), None, "USDC").amount, d("0"));
    });
}

/// USDC убрали из списков после покупки: выручка в ней уже есть — едет. K у биржи покупки при входе не было, а сейчас есть, — едет тоже, и K записан в сделку.
#[test]
fn removed_currency_still_goes_home() {
    big(async {
        for known in [true, false] {
            let (core, tills) = stand(&format!("770-way-removed-{known}")).await;
            rich(&tills);
            for id in ["bingx", "mexc"] {
                for key in ["venue.networks_stale_s", "venue.book_stale_ms"] {
                    set(&core, key, Scope::Venue(id.into()), json!(60_000)).await;
                }
            }
            let mut x = sold(&core, "a1", &[("USDC", "40")]).await;
            if !known {
                x.cash.as_mut().unwrap().k.retain(|k| k.venue != v("bingx") || k.cur != "USDC");
            }
            // Часть продана за USDC, а сейчас сделка продаёт за USDT: выручка в USDC держит и валюту, и её адрес.
            ledger::save(&core, &x).await;
            for id in ["bingx", "mexc"] {
                set(&core, "venue.quote_list", Scope::Venue(id.into()), json!(["USDT"])).await;
            }
            arb::core::rebuild::rebuild(&core).await;
            assert!(usdc(&core).contract.is_some(), "адрес USDC после пересборки");
            close(&core, x).await;
            until("вернулись", &core, || back(&state(&core, "a1", None))).await;
            assert_eq!(tills.sent(), [row("USDC", "40")], "{known}");
            assert!(of(&core, "a1").cash.unwrap().k.iter().any(|k| k.venue == v("bingx") && k.cur == "USDC"), "{known}");
        }
    });
}

/// Две части по 50 USDC: пока о первом выводе биржа не ответила, второй не уходит; номер есть — уходит сразу, зачисления первого не ждёт.
#[test]
fn second_twin_waits_only_for_the_number() {
    big(async {
        let (core, tills) = stand("770-way-twins").await;
        rich(&tills);
        tills.st().hidden = true;
        tills.say(&[Say::Hold]);
        waiting(&core, "a1", &[(None, "USDC", "50"), (Some(2), "USDC", "50")]).await;
        cash_return_retry::resume(&core);
        until("первый", &core, || tills.sent().len() == 1).await;
        a_while().await;
        assert_eq!(tills.sent().len(), 1, "первый без номера");
        tills.open();
        until("второй", &core, || tills.sent().len() == 2).await;
        assert!(!back(&state(&core, "a1", None)) && !back(&state(&core, "a1", Some(2))), "зачисления ещё нет");
        let mut ids = tills.ids();
        ids.sort();
        assert_eq!(ids, ["a1u1", "a1v2u1"]);
        tills.st().hidden = false;
        until("вернулись", &core, || back(&state(&core, "a1", None)) && back(&state(&core, "a1", Some(2)))).await;
        assert_eq!(tills.sent().len(), 2);
    });
}

/// Ответ о первом потерян: такой же вывод — этой сделки и другой — ждёт с причиной, повторы целы; другая сумма едет. Человек решил о первом — едут и они.
#[test]
fn unclear_twin_is_waited_for() {
    big(async {
        let (core, tills) = stand("770-way-unclear").await;
        rich(&tills);
        tills.say(&[Say::Lost]);
        waiting(&core, "a1", &[(None, "USDC", "50")]).await;
        cash_return_retry::resume(&core);
        until("неизвестно", &core, || matches!(state(&core, "a1", None), UsdtReturn::NotReturned { maybe_sent: Some(true), .. })).await;
        for (id, sum) in [("b1", "50"), ("b2", "51")] {
            waiting(&core, id, &[(None, "USDC", sum)]).await;
            cash_return_retry::schedule(&core, id, &(&v("mexc")).into());
        }
        until("другая сумма", &core, || back(&state(&core, "b2", None))).await;
        until("ждёт", &core, || why(&state(&core, "b1", None)).contains("не отличит")).await;
        a_while().await;
        assert!(matches!(state(&core, "b1", None), UsdtReturn::Retrying { tries: 0, .. }), "{:?}", state(&core, "b1", None));
        assert_eq!(tills.sent().len(), 2);
        let hand = UsdtReturn::Manual { amount: d("50"), at: v("mexc"), to: v("bingx"), by: "тест".into(), credited: None, cur: None, no: None };
        st::set(&core, "a1", hand, "").await;
        until("поехал", &core, || back(&state(&core, "b1", None))).await;
        assert_eq!(tills.sent().len(), 3);
    });
}

/// Списки валют сняли, бот перезапустили, а исход первого вывода неизвестен: такой же второй ждёт с причиной и едет, как только человек решил о первом.
#[test]
fn twin_wakes_without_the_lists() {
    big(async {
        let (old, tills) = stand("770-way-unlisted").await;
        rich(&tills);
        waiting(&old, "a1", &[(None, "USDC", "50")]).await;
        let lost = UsdtReturn::NotReturned { result_at_failure: None, amount: d("50"), at: v("mexc"), why: "составлено".into(), maybe_sent: Some(true), cur: Some("USDC".into()), no: None };
        st::set(&old, "a1", lost, "").await;
        waiting(&old, "b1", &[(None, "USDC", "50")]).await;
        for id in ["bingx", "mexc"] {
            old.inner.deps.settings.set("venue.quote_list", Scope::Venue(id.into()), None, "тест").await.unwrap();
        }
        old.inner.deals.lock().unwrap().clear();
        let core = Core::start(old.inner.deps.clone()).await;
        *core.inner.networks.write().unwrap() = old.inner.networks.read().unwrap().clone();
        *core.inner.cash_addr.write().unwrap() = old.inner.cash_addr.read().unwrap().clone();
        *core.inner.usdt_other.write().unwrap() = old.inner.usdt_other.read().unwrap().clone();
        *core.inner.kinds.write().unwrap() = old.inner.kinds.read().unwrap().clone();
        arb::core::rebuild::rebuild(&core).await;
        assert!(usdc(&core).contract.is_some(), "адрес держит часть");
        assert!(arb::core::cash_rate::unit(&core, "USDT", false).is_none(), "списков нет");
        cash_return_retry::resume(&core);
        until("ждёт", &core, || why(&state(&core, "b1", None)).contains("не отличит")).await;
        a_while().await;
        assert_eq!(tills.sent(), []);
        let hand = UsdtReturn::Manual { amount: d("50"), at: v("mexc"), to: v("bingx"), by: "тест".into(), credited: None, cur: None, no: None };
        st::set(&core, "a1", hand, "").await;
        until("поехал", &core, || back(&state(&core, "b1", None))).await;
        assert_eq!(tills.sent(), [row("USDC", "50")]);
    });
}

/// Сколько раз человеку сообщили, что возврат ждёт.
async fn called(core: &Core) -> usize {
    let log = core.inner.deps.journal.list(1000, None).await.unwrap();
    log.iter().filter(|r| r.message.contains("человеку сообщено, что возврат ждёт")).count()
}

/// Адрес валюты пропал, а пересборка его ставит: повтор ждёт только её, человека не зовут.
#[test]
fn retry_asks_for_the_rebuild_first() {
    big(async {
        let (core, tills) = stand("770-way-rebuild").await;
        rich(&tills);
        waiting(&core, "a1", &[(None, "USDC", "50")]).await;
        core.inner.cash_addr.write().unwrap().clear();
        cash_return_retry::resume(&core);
        until("поехала", &core, || back(&state(&core, "a1", None))).await;
        assert!(of(&core, "a1").timeline.iter().any(|(_, t)| t.starts_with("Возврат USDT стоит: адрес USDC")), "{:?}", of(&core, "a1").timeline);
        assert_eq!((called(&core).await, tills.sent()), (0, vec![row("USDC", "50")]));
    });
}

/// Часть ждёт повтора, бот перезапущен, а адресов валют нет и после пересборок: повторы целы, сколько бы их пауз ни прошло, человеку — одно сообщение. Справочник пришёл — едет.
#[test]
fn retry_without_the_address_is_not_spent() {
    big(async {
        let (old, tills) = stand("770-way-late").await;
        rich(&tills);
        waiting(&old, "a1", &[(None, "USDC", "50")]).await;
        old.inner.deals.lock().unwrap().clear();
        let core = Core::start(old.inner.deps.clone()).await;
        *core.inner.kinds.write().unwrap() = old.inner.kinds.read().unwrap().clone();
        cash_return_retry::resume(&core);
        until("ждёт", &core, || why(&state(&core, "a1", None)).contains("адрес USDC")).await;
        for _ in 0..5 {
            core.request_rebuild();
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        assert_eq!(called(&core).await, 1);
        assert!(matches!(state(&core, "a1", None), UsdtReturn::Retrying { tries: 0, .. }), "{:?}", state(&core, "a1", None));
        assert_eq!(tills.sent(), []);
        *core.inner.networks.write().unwrap() = old.inner.networks.read().unwrap().clone();
        core.request_rebuild();
        until("поехала", &core, || back(&state(&core, "a1", None))).await;
        assert_eq!(tills.sent(), [row("USDC", "50")]);
    });
}

/// Биржа покупки этой валюты не знает: её нет ни в списке биржи, ни в записи сделки. Повтор её не везёт — решает человек, причина названа.
#[test]
fn unknown_currency_is_not_sent_by_a_retry() {
    big(async {
        let (core, tills) = stand("770-way-foreign").await;
        rich(&tills);
        waiting(&core, "a1", &[(None, "USDC", "50")]).await;
        let mut x = of(&core, "a1");
        x.cash.as_mut().unwrap().k.retain(|k| k.venue != v("bingx") || k.cur != "USDC");
        ledger::save(&core, &x).await;
        cash_return_retry::resume(&core);
        until("отказ", &core, || matches!(state(&core, "a1", None), UsdtReturn::NotReturned { maybe_sent: Some(false), .. })).await;
        let why = why(&state(&core, "a1", None));
        assert!(why.contains("bingx: USDC нет ни в списке валют биржи, ни в записи сделки"), "{why}");
        assert_eq!(tills.sent(), []);
    });
}

/// Задача первого вывода оборвалась посреди запроса: первый — «не вернулись, мог уйти», второй не висит, а ждёт решения о нём с причиной.
#[test]
fn broken_task_does_not_hold_the_twin_forever() {
    big(async {
        let (core, tills) = stand("770-way-panic").await;
        rich(&tills);
        tills.say(&[Say::Panic]);
        waiting(&core, "a1", &[(None, "USDC", "50"), (Some(2), "USDC", "50")]).await;
        cash_return_retry::resume(&core);
        let parts = || [state(&core, "a1", None), state(&core, "a1", Some(2))];
        until("оборвана", &core, || parts().iter().any(|p| matches!(p, UsdtReturn::NotReturned { maybe_sent: Some(true), .. }))).await;
        until("ждёт решения", &core, || parts().iter().any(|p| why(p).contains("не отличит"))).await;
        assert_eq!(tills.sent().len(), 1);
        let broken = parts().into_iter().find(|p| matches!(p, UsdtReturn::NotReturned { .. })).unwrap().spot();
        let hand = UsdtReturn::Manual { amount: d("50"), at: v("mexc"), to: v("bingx"), by: "тест".into(), credited: None, cur: None, no: broken.no };
        st::set(&core, "a1", hand, "").await;
        until("второй вернулся", &core, || parts().iter().any(back)).await;
        assert_eq!(tills.sent().len(), 2);
    });
}

/// Бот остановлен посреди повтора: задача снята вместе с программой, и запись о ней прежняя — «идёт», с принятым выводом. По ней следующий запуск ищет вывод сам.
#[test]
fn planned_stop_leaves_the_record_alone() {
    let path = std::sync::Arc::new(std::sync::Mutex::new(std::path::PathBuf::new()));
    let told = path.clone();
    big(async move {
        let (core, tills) = stand("770-way-stop").await;
        rich(&tills);
        tills.st().hidden = true;
        waiting(&core, "a1", &[(None, "USDC", "50")]).await;
        cash_return_retry::resume(&core);
        until("вывод принят", &core, || !of(&core, "a1").usdt_accepted.is_empty()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        *told.lock().unwrap() = core.inner.deps.data_dir.clone();
    });
    // Среда закрыта, задача попытки снята на ходу.
    let dir = path.lock().unwrap().clone();
    // Файлов базы несколько: нужен тот, где учёт.
    let read = |p: std::path::PathBuf| {
        let base = rusqlite::Connection::open(p).ok()?;
        base.query_row("SELECT body FROM core_state WHERE kind = 'deal' AND id = 'a1'", [], |r| r.get::<_, String>(0)).ok()
    };
    let body = std::fs::read_dir(&dir).unwrap().filter_map(|x| read(x.unwrap().path())).next().expect("сделка в базе стенда");
    let x: Deal = serde_json::from_str(&body).unwrap();
    assert!(matches!(x.usdt_return, Some(UsdtReturn::Pending { .. })), "{:?}", x.usdt_return);
    assert_eq!(x.usdt_accepted.len(), 1);
}

/// Первый ждёт денег и вывода ещё не просил: такой же второй за ним не стоит.
#[test]
fn part_without_money_holds_nobody() {
    big(async {
        let (core, tills) = stand("770-way-poor").await;
        // Остаток спрашивают раз в 5 с: первая увидела ноль и ждёт, деньги пришли сразу после.
        for (key, x) in [("usdt_return.balance_wait_ms", 20000), ("usdt_return.balance_poll_ms", 5000)] {
            set(&core, key, Scope::Global, json!(x)).await;
        }
        tills.put("mexc", "USDC", "0");
        close(&core, sold(&core, "a1", &[("USDC", "50")]).await).await;
        until("первая ждёт денег", &core, || !tills.st().asked.is_empty()).await;
        tills.put("mexc", "USDC", "100");
        waiting(&core, "b1", &[(None, "USDC", "50")]).await;
        cash_return_retry::schedule(&core, "b1", &(&v("mexc")).into());
        until("вторая", &core, || back(&state(&core, "b1", None))).await;
        assert_eq!(tills.ids(), ["b1u1"], "первая вывода ещё не просила");
        until("первая", &core, || back(&state(&core, "a1", None))).await;
    });
}

/// Список валют сняли, а сделки со снимком нет: подпись у части осталась, но едет она прежним путём и с прежним отказом — USDT на биржу с основной USDC не уходит.
#[test]
fn signature_without_a_list_is_the_old_way() {
    big(async {
        let (core, tills) = stand("770-way-signed").await;
        rich(&tills);
        let mut x = deal("a1", way(Some(ETHEREUM.chain()), "bingx", "mexc"), vec![]);
        x.sells.push(fill("mexc", &x.direction.asset, Cash::Base, Side::Sell, "1", "50", &[]));
        x.usdt_return = Some(UsdtReturn::Retrying { amount: d("50"), from: v("mexc"), to: v("bingx"), tries: 0, why: "составлено".into(), cur: Some("USDT".into()), no: None });
        assert!(x.cash.is_none());
        let settings = &core.inner.deps.settings;
        for id in ["bingx", "mexc"] {
            settings.set("venue.quote_list", Scope::Venue(id.into()), None, "тест").await.unwrap();
        }
        settings.mark_now("venue.quote_base_fixed", Scope::Venue("bingx".into()), |_| None, "тест").unwrap();
        set(&core, "venue.quote_asset", Scope::Venue("bingx".into()), json!("USDC")).await;
        ledger::save(&core, &x).await;
        cash_return_retry::resume(&core);
        until("отказ", &core, || of(&core, "a1").timeline.iter().any(|(_, t)| t.contains("конвертаций нет"))).await;
        assert_eq!(tills.sent(), []);
    });
}

/// Отказ биржи доказан — место свободно сразу: второй едет, не дожидаясь повтора первого.
#[test]
fn refused_twin_frees_the_place() {
    big(async {
        let (core, tills) = stand("770-way-refused").await;
        rich(&tills);
        tills.say(&[Say::Poor]);
        waiting(&core, "a1", &[(None, "USDC", "50"), (Some(2), "USDC", "50")]).await;
        cash_return_retry::resume(&core);
        until("вернулись", &core, || back(&state(&core, "a1", None)) && back(&state(&core, "a1", Some(2)))).await;
        assert_eq!(tills.sent().len(), 3, "отказ и два вывода");
    });
}

/// На бирже 50 USDC, а у сделки две части — 50 и 30: деньги одной другая не тратит, ни одна не ушла. Пришли остальные — уехали обе.
#[test]
fn part_does_not_spend_the_other_part() {
    big(async {
        let (core, tills) = stand("770-way-beside").await;
        tills.put("mexc", "USDC", "50");
        waiting(&core, "a1", &[(None, "USDC", "50"), (Some(2), "USDC", "30")]).await;
        cash_return_retry::resume(&core);
        until("не хватает", &core, || [None, Some(2)].into_iter().all(|no| matches!(state(&core, "a1", no), UsdtReturn::Retrying { tries: 1, .. }))).await;
        assert_eq!(tills.sent(), []);
        tills.put("mexc", "USDC", "80");
        until("вернулись", &core, || back(&state(&core, "a1", None)) && back(&state(&core, "a1", Some(2)))).await;
    });
}

/// База не приняла запись «вывод просим» — вывода нет, повтор не потрачен. Приняла — вывод один.
#[test]
fn unsaved_attempt_is_not_sent() {
    big(async {
        let (core, tills) = stand("770-way-base").await;
        rich(&tills);
        waiting(&core, "a1", &[(None, "USDC", "50")]).await;
        let sql = "CREATE TRIGGER stop_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' AND NEW.body LIKE '%\"state\":\"pending\"%' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;";
        core.inner.deps.db.ledger().write(move |c| c.execute_batch(sql)).await.unwrap();
        cash_return_retry::resume(&core);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(tills.sent(), []);
        assert!(matches!(state(&core, "a1", None), UsdtReturn::Retrying { tries: 0, .. }), "{:?}", state(&core, "a1", None));
        core.inner.deps.db.ledger().write(|c| c.execute_batch("DROP TRIGGER stop_770")).await.unwrap();
        until("вернулись", &core, || back(&state(&core, "a1", None))).await;
        assert_eq!(tills.sent(), [row("USDC", "50")]);
    });
}

/// Сделка вошла с выключенным возвратом: выручка остаётся на месте, хотя настройку потом включили. «Продать и перегнать» — решение человека: едет.
#[test]
fn switched_off_return_sends_nothing() {
    big(async {
        let (core, tills) = stand("770-way-off").await;
        rich(&tills);
        for (id, pressed) in [("a1", false), ("a2", true)] {
            let mut x = sold(&core, id, &[("USDC", "40")]).await;
            x.cash.as_mut().unwrap().goes = Some(Goes::Off);
            x.return_usdt = pressed;
            close(&core, x).await;
        }
        until("нажатая", &core, || back(&state(&core, "a2", None))).await;
        a_while().await;
        assert_eq!(tills.ids(), ["a2u"]);
        assert!(of(&core, "a1").usdt_return.is_none());
    });
}

/// Перевод на счёт вывода нашёлся в истории биржи: «Проверить снова» продолжает ту часть, чья это запись, — уходит 100 USDC, а 70 USDT другой части не тронуты.
#[test]
fn money_on_the_withdraw_account_leaves_as_itself() {
    use arb::gateway::fund_book::{self, Dest, Key, Sent, Step as Book};
    big(async {
        let (core, tills) = stand("770-way-book").await;
        rich(&tills);
        let id = "770-way-book";
        let mut x = sold(&core, id, &[("USDT", "70"), ("USDC", "100")]).await;
        x.step = Step::Closed;
        let lost = |sum: &str, cur: &str, no| UsdtReturn::NotReturned { result_at_failure: None, amount: d(sum), at: v("mexc"), why: "составлено".into(), maybe_sent: Some(false), cur: Some(cur.into()), no };
        (x.usdt_return, x.usdt_return_parts) = (Some(lost("70", "USDT", None)), vec![lost("100", "USDC", Some(2))]);
        ledger::save(&core, &x).await;
        let key = Key { relay: format!("{id}#2"), venue: "mexc".into(), ticker: "USDC".into() };
        let sent = Sent { asked: d("100"), client_id: "c1".into(), at: 0, from: "SPOT".into(), to: "FUND".into(), dest: Dest::WithdrawAcc };
        fund_book::set(&key, |_| Some(Book::Unknown { last: Box::new(Book::Moving { sent, prev: None }), why: "нет ответа".into() })).unwrap();
        let got = arb::core::fund_book_cmd::command(&core, &ManualAction::FundCheck { key: key.id() }, "тест").await.unwrap().unwrap();
        assert!(got.contains("перегон USDC mexc → bingx запущен (сумма части 100)"), "{got}");
        until("вернулась", &core, || back(&state(&core, id, Some(2)))).await;
        assert_eq!(tills.sent(), [row("USDC", "100")]);
        assert!(matches!(state(&core, id, None), UsdtReturn::NotReturned { .. }));
        assert!(matches!(fund_book::step(&key), Ok(Some(Book::Done))), "запись книги закрыта вместе с частью");
    });
}

/// То же, а дойдёт меньше минимума депозита: «Проверить снова» — не согласие на малую сумму: вывода нет, в ответе обе суммы, часть ждёт кнопки.
#[test]
fn checking_again_does_not_agree_to_a_small_sum() {
    use arb::gateway::fund_book::{self, Dest, Key, Sent, Step as Book};
    big(async {
        let id = "770-way-small";
        let (core, tills) = stand(id).await;
        rich(&tills);
        for at in ["mexc", "bingx"] {
            set(&core, "venue.networks_stale_s", Scope::Venue(at.into()), json!(3600)).await;
        }
        for i in core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()) {
            (i.withdraw_fee, i.withdraw_fee_pct, i.withdraw_min, i.deposit_min, i.updated_at) = (Some(d("1")), None, Some(d("1")), Some(d("5")), chrono::Utc::now());
        }
        let mut x = sold(&core, id, &[("USDT", "5.5")]).await;
        x.step = Step::Closed;
        x.usdt_return = Some(UsdtReturn::NotReturned { result_at_failure: None, amount: d("5.5"), at: v("mexc"), why: "составлено".into(), maybe_sent: Some(false), cur: Some("USDT".into()), no: None });
        ledger::save(&core, &x).await;
        let key = Key { relay: id.into(), venue: "mexc".into(), ticker: "USDT".into() };
        let sent = Sent { asked: d("5.5"), client_id: "c1".into(), at: 0, from: "SPOT".into(), to: "FUND".into(), dest: Dest::WithdrawAcc };
        fund_book::set(&key, |_| Some(Book::Unknown { last: Box::new(Book::Moving { sent, prev: None }), why: "нет ответа".into() })).unwrap();
        let got = arb::core::fund_book_cmd::command(&core, &ManualAction::FundCheck { key: key.id() }, "тест").await.unwrap().unwrap();
        assert!(got.contains("из 5.5 USDT дойдёт 4.5, а BingX зачисляет от 5") && got.contains("подтвердите второй раз"), "{got}");
        a_while().await;
        assert!(tills.sent().is_empty());
        assert!(matches!(state(&core, id, None), UsdtReturn::NotReturned { .. }));
        assert!(matches!(fund_book::step(&key), Ok(Some(Book::OnWithdrawAcc { .. }))), "деньги по книге — на счёте вывода");
    });
}

/// Продано на DEX за USDC: остаток кошелька спрашивают по адресу токена — по тикеру кошелёк знает только валюту сети — и уходит USDC.
#[test]
fn wallet_is_asked_by_the_token() {
    big(async {
        let (core, tills) = stand("770-way-dex").await;
        // Имя своей сети кошелёк DEX берёт из этой настройки, какой бы ни была сеть (transfers.rs own_name, решение 430).
        set(&core, "venue.bsc_network", Scope::Venue("ethereum_dex".into()), json!("ERC20")).await;
        set(&core, "venue.status_poll_ms", Scope::Venue("ethereum_dex".into()), json!(100)).await;
        let token = usdc(&core).contract.unwrap();
        tills.put("ethereum_dex", &format!("{token:#x}"), "50");
        let mut x = sold(&core, "a1", &[]).await;
        (x.direction, x.at, x.step) = (way(Some(ETHEREUM.chain()), "bingx", "ethereum_dex"), v("ethereum_dex"), Step::Closed);
        // Снимок валют сделка получает при покупке: K у площадки DEX — биржи направления.
        arb::core::deal_cash::learn(&core, &mut x, &v("bingx"));
        arb::core::proceeds_ledger::add(&core, &mut x, &v("ethereum_dex"), &Cash::Token(Box::new(("USDC".into(), token))), d("40")).await;
        x.usdt_return = Some(UsdtReturn::Retrying { amount: d("40"), from: v("ethereum_dex"), to: v("bingx"), tries: 0, why: "составлено".into(), cur: Some("USDC".into()), no: None });
        ledger::save(&core, &x).await;
        cash_return_retry::resume(&core);
        until("вывод", &core, || !tills.sent().is_empty()).await;
        let (at, cur, _, sum) = tills.sent().remove(0);
        assert_eq!((at.as_str(), cur.as_str(), sum), ("ethereum_dex", "USDC", d("40")));
        assert_eq!(tills.st().sent[0].1.asset.contract, Some(token));
    });
}
