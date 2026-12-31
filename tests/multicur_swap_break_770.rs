//! Файл: tests/multicur_swap_break_770.rs
//! Что проверяет: решение 770, П6.2, проект 6.6 — обрыв обмена: живой процесс только ищет; после перезапуска новый ордер — только когда доказано, что прежнего не
//! было, и один; ордер, который на бирже есть, бот находит сам; чего-то не хватает — человек, второго ордера нет.
//! Проверка механизма, не запись: биржа и сроки составлены. Перезапуск — та же база: запись прежнего процесса и ledger_load.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_return_state::{Account, Swap, UsdtReturn};
use arb::core::types::*;
use arb::core::{Core, cash_swap};
use arb::gateway::contract::Venue;
use arb::gateway::order_proof::OrderProof;
use arb::gateway::pending::PendingRef;
use arb::settings::scope::Scope;
use chrono::{DateTime, TimeDelta, Utc};
use multicur_money_common::{d, keep};
use multicur_net_common::big;
use multicur_swap_common::*;
use serde_json::json;
use t533_common::{set, v};

const OLD: &str = "mexc-old";

/// Сроки биржи стенда: окно 200 мс, память — час.
fn proof() -> OrderProof {
    OrderProof { window_ms: 200, lead_ms: 100, memory_ms: 3_600_000, same_id: false }
}

/// Ордер 100 USDC, который записал прежний процесс.
fn sent(at: DateTime<Utc>, account: Option<&str>, order_id: Option<&str>) -> Swap {
    let req = TradeRequest {
        venue: v("mexc"), asset: Asset { chain: None, ticker: "USDC".into(), contract: None }, side: Side::Sell, qty: d("100"), worst_price: OwnPx::for_test(d("0.9999")),
        deal_id: "a1".into(), route: None, exit_position: false, remeasure: None, cash: Cash::Base, client_id: Some(OLD.into()),
    };
    Swap::Sent {
        pending: Box::new(PendingRef::order("USDCUSDT", OLD, req.qty, &req.cash)),
        req: Box::new(req),
        order_id: order_id.map(Into::into),
        expect: d("99.99"),
        at,
        window_ms: Some(200),
        account: account.map(|a| Account::of(a, OLD)),
        ask: None,
    }
}

/// Ядро и биржа, на которой этот ордер ещё не искали; обмен — в базе, учёт пуст, как после запуска.
async fn stopped(name: &str, step: Swap) -> (Core, Bank) {
    let (core, bank) = stand(name).await;
    bank.put("USDC", "100");
    bank.st().proof = Some(proof());
    keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", step))]).await;
    core.inner.deals.lock().unwrap().clear();
    (core, bank)
}

async fn restart(core: &Core) {
    arb::core::ledger_load::load(core).await;
}

fn asked_person(core: &Core) -> bool {
    matches!(back(core, "a1").swap().map(|c| c.step), Some(Swap::Sent { ask: Some(_), .. }))
}

async fn over(core: &Core) {
    until("обмен", core, || back(core, "a1").swap().is_none()).await;
}

/// Ставит ордер прежнего процесса на биржу стенда: он исполнился.
async fn placed(bank: &Bank) {
    let Swap::Sent { req, .. } = sent(Utc::now(), None, None) else { unreachable!() };
    bank.trade(*req).await.unwrap();
}

/// Ответ потерян, ордера на бирже не видно: процесс ищет, зовёт человека и нового не ставит. Ордер нашёлся — итог принят.
#[test]
fn live_process_only_searches() {
    big(async {
        let (core, bank) = stand("770-break-live").await;
        bank.put("USDC", "100");
        bank.st().proof = Some(proof());
        bank.st().finds = false;
        bank.act(&[Act::Lost { placed: true }]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("человек", &core, || asked_person(&core)).await;
        assert!(back(&core, "a1").human().is_some());
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!((bank.sent().len(), bank.st().asked[0]), (1, 0), "живой процесс не доказывает, а ищет");
        bank.st().finds = true;
        over(&core).await;
        assert_eq!(bank.sent().len(), 1);
        assert_eq!(back(&core, "a1").amount(), d("99.99"));
    });
}

/// Срок задан — человека зовут, когда он вышел, а не после второго «не найден».
#[test]
fn person_is_called_when_the_time_is_out() {
    big(async {
        let (core, bank) = stand("770-break-max").await;
        set(&core, "risk.outcome_max_s", Scope::Global, json!(1)).await;
        bank.put("USDC", "100");
        bank.act(&[Act::Lost { placed: false }]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("поиск", &core, || bank.st().asked[1] > 4).await;
        assert!(!asked_person(&core));
        until("человек", &core, || asked_person(&core)).await;
    });
}

/// Ордера не было: после срока и двух ответов «нет» — один новый, с новым ID; у биржи, которая повтор ID отклоняет, — с прежним.
#[test]
fn break_after_id_places_one_order() {
    big(async {
        for same_id in [false, true] {
            let (core, bank) = stopped(&format!("770-break-none-{same_id}"), sent(Utc::now(), Some("счёт-1"), None)).await;
            bank.st().proof = Some(OrderProof { same_id, ..proof() });
            restart(&core).await;
            over(&core).await;
            let orders = bank.st().orders.clone();
            assert_eq!((orders.len(), orders[0].1.client_id.as_deref() == Some(OLD)), (1, same_id));
            assert!(bank.st().asked[0] >= 2);
        }
    });
}

/// Один ответ «ордера нет» — не доказательство: второй раз биржа ордер нашла — он принят, нового нет. Сбой чтения между двумя «нет» начинает счёт с начала.
#[test]
fn one_absent_answer_is_not_a_proof() {
    big(async {
        for (i, told) in [vec![Ask::Absent], vec![Ask::Absent, Ask::Fails, Ask::Absent]].into_iter().enumerate() {
            // Отправка позже запуска: срок — ровно от неё, окно 200 мс и 100 мс запаса.
            let at = Utc::now() + TimeDelta::seconds(3);
            let (core, bank) = stopped(&format!("770-break-one-no-{i}"), sent(at, Some("счёт-1"), None)).await;
            placed(&bank).await;
            bank.st().told_absent = Some((at + TimeDelta::milliseconds(300), told.into()));
            restart(&core).await;
            over(&core).await;
            assert!(Utc::now() >= at + TimeDelta::milliseconds(300));
            assert_eq!((bank.sent().len(), back(&core, "a1").amount()), (1, d("99.99")), "{i}: найден прежний");
            assert!(bank.st().told_absent.as_ref().unwrap().1.is_empty(), "{i}");
        }
    });
}

/// Обмен поднимается после перезапуска, и его же начинают снова: задача одна — пока ордер идёт, второй его не ищет; один ордер, один ID.
#[test]
fn start_during_resume_is_one_task() {
    big(async {
        let (core, bank) = stopped("770-break-one-task", ready()).await;
        bank.act(&[Act::Hang]);
        restart(&core).await;
        cash_swap::start(&core, "a1", &mexc());
        until("ордер", &core, || bank.sent().len() == 1).await;
        cash_swap::start(&core, "a1", &mexc());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(bank.count(), (1, 1, 0));
        bank.open();
        over(&core).await;
        assert_eq!((bank.sent().len(), bank.st().ids), (1, 1));
    });
}

/// Повтор с прежним ID биржа отклонила: отказ не доказывает, что ордера нет, — его ищут, нового не ставят.
#[test]
fn refusal_of_the_repeated_id_is_not_believed() {
    big(async {
        let (core, bank) = stopped("770-break-repeat", sent(Utc::now(), Some("счёт-1"), None)).await;
        bank.st().proof = Some(OrderProof { same_id: true, ..proof() });
        bank.act(&[Act::No { code: arb::gateway::errors::ErrorCode::OrderRejected, unsent: false }]);
        restart(&core).await;
        until("человек", &core, || bank.sent().len() == 1 && asked_person(&core)).await;
        core.inner.swaps.pairs();
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(bank.sent().len(), 1);
    });
}

/// Срок — от более позднего: ордер записан час назад, а процесс запущен сейчас. До конца окна нового ордера нет. Записанное окно больше нынешнего — действует оно.
#[test]
fn proof_starts_from_latest() {
    big(async {
        for (window, saved) in [(1_500, 200), (200, 1_500)] {
            let mut step = sent(Utc::now() - TimeDelta::minutes(30), Some("счёт-1"), None);
            if let Swap::Sent { window_ms, .. } = &mut step {
                *window_ms = Some(saved);
            }
            let before = Utc::now();
            let (core, bank) = stopped(&format!("770-break-latest-{window}"), step).await;
            bank.st().proof = Some(OrderProof { window_ms: window, ..proof() });
            restart(&core).await;
            over(&core).await;
            let first = bank.st().orders[0].0;
            assert!(first >= before + TimeDelta::milliseconds(1_600), "{window} {saved}: {}", first - before);
        }
    });
}

/// Окно подписи в настройке сменили после отправки: срок доказательства — по большему из записанного с ID и нынешнего. Отправка позже запуска — срок известен точно.
#[test]
fn proof_waits_for_the_larger_window() {
    big(async {
        for (window, saved) in [(200, 1_500), (1_500, 200)] {
            let at = Utc::now() + TimeDelta::seconds(3);
            let mut step = sent(at, Some("счёт-1"), None);
            if let Swap::Sent { window_ms, .. } = &mut step {
                *window_ms = Some(saved);
            }
            let (core, bank) = stopped(&format!("770-break-window-{window}"), step).await;
            bank.st().proof = Some(OrderProof { window_ms: window, ..proof() });
            restart(&core).await;
            over(&core).await;
            let first = bank.st().orders[0].0;
            assert!(first >= at + TimeDelta::milliseconds(1_600), "{window} {saved}: {}", first - at);
        }
    });
}

/// Ордер на бирже есть: найден по своему ID, дальше — по номеру; второго нет.
#[test]
fn restart_after_send_adopts_result() {
    big(async {
        for known in [None, Some("n1")] {
            let (core, bank) = stopped(&format!("770-break-found-{known:?}"), sent(Utc::now(), Some("счёт-1"), known)).await;
            placed(&bank).await;
            restart(&core).await;
            over(&core).await;
            assert_eq!((bank.sent().len(), back(&core, "a1").amount()), (1, d("99.99")));
            assert_eq!(bank.st().refs, [Some("n1".to_string())], "итог спрашивали по номеру");
            assert_eq!(bank.st().asked[0], usize::from(known.is_none()), "номер есть — доказывать нечего");
        }
    });
}

/// Доказать нечем — человек, второго ордера нет, а поиск идёт: ордер нашёлся — итог принят.
#[test]
fn unproven_break_is_human() {
    big(async {
        type Turn = fn(&Bank);
        let now = Utc::now();
        let day = now - TimeDelta::days(1);
        let all: [(&str, Swap, Turn); 6] = [
            ("биржа сроков не называет", sent(now, Some("счёт-1"), None), |b| b.st().proof = None),
            ("ответ «нет» не подтверждён", sent(now, Some("счёт-1"), None), |b| b.st().ask = Ask::NotKnown),
            ("биржа уже не помнит", sent(day, Some("счёт-1"), None), |_| {}),
            ("счёт в записи не назван", sent(now, None, None), |_| {}),
            ("не прочитали", sent(now, Some("счёт-1"), None), |b| b.st().ask = Ask::Fails),
            ("биржа счёт не называет", sent(now, None, None), |b| b.st().account = None),
        ];
        for (i, (what, step, turn)) in all.into_iter().enumerate() {
            let (core, bank) = stopped(&format!("770-break-human-{i}"), step).await;
            bank.st().finds = false;
            turn(&bank);
            restart(&core).await;
            until(what, &core, || asked_person(&core)).await;
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert!(bank.sent().is_empty(), "{what}: нового ордера нет");
            placed(&bank).await;
            {
                let mut s = bank.st();
                (s.finds, s.ask) = (true, if s.ask == Ask::Fails { Ask::Truth } else { s.ask });
            }
            over(&core).await;
            assert_eq!(bank.sent().len(), 1, "{what}: ордер нашёлся сам");
        }
    });
}

/// База не принимает записи сделки a1, в которых есть `body`; None — снова принимает.
async fn base_refuses(core: &Core, body: Option<&str>) {
    let mut sql = "DROP TRIGGER IF EXISTS stop_770;".to_string();
    if let Some(body) = body {
        sql += &format!(
            "CREATE TRIGGER stop_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' AND NEW.body LIKE '%{body}%' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;"
        );
    }
    core.inner.deps.db.ledger().write(move |c| c.execute_batch(&sql)).await.unwrap();
}

/// ID ордера в базу не записался — ордера нет. Записалась — обмен идёт.
#[test]
fn unsaved_id_is_not_sent() {
    big(async {
        let (core, bank) = stand("770-break-base").await;
        bank.put("USDC", "100");
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        base_refuses(&core, Some("\"is\":\"sent\"")).await;
        cash_swap::start(&core, "a1", &mexc());
        until("причина", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("не записан в базу"))).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(bank.sent().is_empty(), "без записи ордер потерялся бы после обрыва");
        base_refuses(&core, None).await;
        over(&core).await;
        assert_eq!(bank.sent(), [d("100")]);
    });
}

/// Ордер исполнился на 40 из 100, а итог база не приняла: в памяти он верный, следующий ордер без записи ID не уходит. После перезапуска ордер найден по
/// записанному ID, его 40 засчитаны один раз, и обмен дошёл до конца.
#[test]
fn unsaved_result_is_found_after_restart() {
    big(async {
        let (core, bank) = stand("770-break-result").await;
        bank.put("USDC", "100");
        bank.st().proof = Some(proof());
        bank.act(&[Act::Part("40")]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        base_refuses(&core, Some("\"given\":\"40")).await;
        cash_swap::start(&core, "a1", &mexc());
        until("итог", &core, || back(&core, "a1").swap().is_some_and(|c| c.given == d("40") && c.got == d("39.996"))).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(bank.sent().len(), 1, "второй ордер — только с записанным ID");
        // Процесс умер: его задача больше ничего не меняет, в базе — ордер без итога.
        core.inner.deals.lock().unwrap().clear();
        tokio::time::sleep(Duration::from_millis(100)).await;
        base_refuses(&core, None).await;
        let next = Core::start(core.inner.deps.clone()).await;
        *next.inner.kinds.write().unwrap() = core.inner.kinds.read().unwrap().clone();
        pairs(&next, "mexc", vec![rules("0.1", "5")]);
        until("обмен", &next, || back(&next, "a1").swap().is_none()).await;
        assert_eq!((bank.sent(), back(&next, "a1").amount()), (vec![d("100"), d("60")], d("99.99")));
    });
}

/// Под нашим ID — чужая запись: это не «ордера нет». Человек, второго ордера нет, биржу больше не спрашивают.
#[test]
fn foreign_order_is_refused() {
    big(async {
        for past in [false, true] {
            let step = if past { sent(Utc::now(), Some("счёт-1"), Some("n1")) } else { ready() };
            let (core, bank) = stopped(&format!("770-break-foreign-{past}"), step).await;
            bank.st().foreign = true;
            bank.act(&[Act::Lost { placed: false }]);
            restart(&core).await;
            until("человек", &core, || asked_person(&core)).await;
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert_eq!((bank.sent().len(), bank.st().asked[1]), (usize::from(!past), 1), "{past}");
        }
    });
}

/// Ключ сменили: на другом счёте ничего не спрашивают; вернули — обмен доведён.
#[test]
fn other_account_is_not_asked() {
    big(async {
        let (core, bank) = stopped("770-break-key", sent(Utc::now(), Some("счёт-1"), None)).await;
        bank.st().account = Some("счёт-2");
        restart(&core).await;
        until("человек", &core, || asked_person(&core)).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!((bank.sent().len(), &bank.st().asked[..2]), (0, &[0, 0][..]));
        bank.st().account = Some("счёт-1");
        core.secrets_changed();
        over(&core).await;
        assert_eq!(bank.sent().len(), 1);
    });
}

/// Перезапуск до записи ID: ордера не было — обмен просто идёт. Частично обменянное — на остаток.
#[test]
fn restart_before_id_sends_once() {
    big(async {
        let (core, bank) = stopped("770-break-ready", ready()).await;
        restart(&core).await;
        over(&core).await;
        assert_eq!((bank.sent(), bank.st().asked[0]), (vec![d("100")], 0));
        let mut half = change("USDC", "USDT", "100", "mexc", Swap::Ready { why: Some("ждал".into()) });
        if let UsdtReturn::Converting { given, got, .. } = &mut half {
            (*given, *got) = (d("60"), d("59.9"));
        }
        let (core, bank) = stand("770-break-half").await;
        bank.put("USDC", "100");
        keep(&core, &[sold("a1", half)]).await;
        core.inner.deals.lock().unwrap().clear();
        restart(&core).await;
        over(&core).await;
        assert_eq!((bank.sent(), back(&core, "a1").amount()), (vec![d("40")], d("99.896")));
    });
}
