//! Файл: tests/multicur_swap_break_770.rs
//! Что проверяет: решение 770, П6.2, проект 6.6 — обрыв обмена: живой процесс только ищет; после перезапуска новый ордер — только когда доказано, что прежнего не
//! было, и один; ордер, который на бирже есть, бот находит сам; чего-то не хватает — человек, второго ордера нет.
//! Проверка механизма, не запись: биржа и сроки составлены. Перезапуск — та же база: запись прежнего процесса и ledger_load.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use std::future::Future;
use std::sync::Mutex;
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

/// Кнопки записи об обмене a1: код и команда.
fn buttons(core: &Core) -> Vec<(String, ManualAction)> {
    let all = core.manual_records();
    all.into_iter().filter(|r| r.kind == RecordKind::CashSwap).flat_map(|r| r.buttons).map(|b| (b.code, b.action)).collect()
}

async fn press(core: &Core, action: ManualAction) -> Result<String, String> {
    core.command(ManualCommand { action, source: CommandSource::Ui, by: Some("тест".into()), at: Utc::now() }).await
}

/// Тело теста с нажатиями — по одному: занятость части (cash_return_claim.rs) одна на процесс, а сделка у тестов одна, «a1» на MEXC.
fn pressing<F: Future<Output = ()> + Send + 'static>(body: F) {
    static ONE: Mutex<()> = Mutex::new(());
    let _turn = ONE.lock().unwrap_or_else(|p| p.into_inner());
    big(body);
}

/// Человек ответил «не было», хотя бот этого не доказал: первое нажатие — отказ, второе — да.
async fn insists(core: &Core) {
    let e = press(core, buttons(core)[0].1.clone()).await.unwrap_err();
    assert!(e.contains("нажмите «Проверено: обмена не было»"), "{e}");
    press(core, buttons(core)[1].1.clone()).await.unwrap();
}

/// Почему обмен ждёт.
fn why(core: &Core) -> String {
    match back(core, "a1") { UsdtReturn::Converting { step, .. } => step.words(), x => format!("{x:?}") }
}

/// Строки хронологии с этими словами.
fn lines(core: &Core, what: &str) -> Vec<String> {
    core.deals().iter().find(|x| x.id == "a1").unwrap().timeline.iter().map(|x| x.1.clone()).filter(|t| t.contains(what)).collect()
}

/// Сколько прежних ордеров помнят.
fn priors(core: &Core) -> usize {
    core.deals().iter().find(|x| x.id == "a1").unwrap().cash.as_ref().unwrap().priors.len()
}

/// Живой процесс: ответ на ордер потерян, человек позван. `placed` — есть ли ордер на бирже.
async fn lost(name: &str, placed: bool, proof: Option<OrderProof>) -> (Core, Bank) {
    lost_of(name, placed, proof, ("USDC", "USDT")).await
}

/// То же; что меняют и на что.
async fn lost_of(name: &str, placed: bool, proof: Option<OrderProof>, (give, take): (&str, &str)) -> (Core, Bank) {
    let (core, bank) = stand(name).await;
    bank.put(give, "100");
    // Сроков биржа не называет — и «такого ордера нет» сказать не умеет: у настоящих одно без другого не бывает.
    if proof.is_none() {
        bank.st().ask = Ask::NotKnown;
    }
    (bank.st().proof, bank.st().finds) = (proof, false);
    bank.act(&[Act::Lost { placed }]);
    keep(&core, &[sold("a1", change(give, take, "100", "bingx", ready()))]).await;
    assert!(buttons(&core).is_empty(), "исход известен — кнопки нет");
    cash_swap::start(&core, "a1", &mexc());
    until("человек", &core, || asked_person(&core)).await;
    (core, bank)
}

/// «Обмена не было — обменять»: бот проверяет сам. Ордер на бирже есть — отказ с его номером; срок запроса не вышел — отказ со временем, до которого ждать; вышел, и биржа дважды ответила «нет» — один новый
/// ордер, у биржи, которая повтор ID отклоняет, — с прежним ID. Запись о прежнем ордере лежит в сделке, пока его ищут.
#[test]
fn button_swaps_again_only_after_its_own_check() {
    pressing(async {
        let (core, bank) = lost("770-press-there", true, Some(proof())).await;
        let all = buttons(&core);
        assert_eq!(all.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["swap_no"]);
        bank.st().finds = true;
        tokio::time::sleep(Duration::from_millis(1)).await;
        let e = press(&core, all[0].1.clone()).await;
        assert!(e.is_err() || bank.sent().len() == 1, "{e:?}");
        over(&core).await;
        assert_eq!(bank.sent().len(), 1, "второго ордера нет");

        let (core, bank) = lost("770-press-early", false, Some(OrderProof { window_ms: 60_000, ..proof() })).await;
        let e = press(&core, buttons(&core)[0].1.clone()).await.unwrap_err();
        assert!(e.contains("биржа ещё может принять прошлый запрос — повторите после "), "{e}");
        assert_eq!((bank.sent().len(), buttons(&core).len()), (1, 1));

        for same_id in [false, true] {
            let (core, bank) = lost(&format!("770-press-none-{same_id}"), false, Some(OrderProof { same_id, ..proof() })).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            bank.st().finds = true;
            let first = bank.st().orders[0].1.client_id.clone();
            let said = press(&core, buttons(&core)[0].1.clone()).await.unwrap();
            assert!(said.contains("не было (интерфейс) — меняем заново"), "{said}");
            over(&core).await;
            let second = bank.st().orders[1].1.client_id.clone();
            assert_eq!((bank.sent().len(), first == second), (2, same_id));
            assert_eq!(back(&core, "a1").amount(), d("99.99"));
            // Новый ордер с прежним ID биржа находит по нему же: «прежний нашёлся» бот не говорит.
            a_while().await;
            let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
            assert!(!x.timeline.iter().any(|(_, t)| t.contains("всё-таки исполнился")), "{:#?}", x.timeline);
            // Итог нового есть — о прежнем спросили один раз; с тем же ID спрашивать не о чем.
            assert_eq!((priors(&core), lines(&core, "не нашёлся: биржа такого ордера не знает — бот больше не ищет").len()), (0, usize::from(!same_id)), "{:#?}", x.timeline);
        }
    });
}

/// Доказать нечем — биржа сроков не называет: первое нажатие — отказ и вторая кнопка, второе меняет. «Проверено» без показанного бот за ответ не считает; состояние сменилось — отказ.
#[test]
fn second_question_comes_when_nothing_proves() {
    pressing(async {
        let (core, bank) = lost("770-press-ask", false, None).await;
        let ManualAction::CashSwap { deal_id, mark, .. } = buttons(&core)[0].1.clone() else { unreachable!() };
        let e = press(&core, ManualAction::CashSwap { deal_id: deal_id.clone(), mark: mark.clone(), seen: Some(vec![]) }).await.unwrap_err();
        assert!(e.contains("сам бот не доказал") && e.contains("нажмите «Проверено: обмена не было»"), "{e}");
        assert_eq!(bank.sent().len(), 1);
        let e = press(&core, ManualAction::CashSwap { deal_id, mark: format!("{mark}0"), seen: None }).await.unwrap_err();
        assert!(e.contains("Состояние обмена изменилось"), "{e}");
        let all = buttons(&core);
        assert_eq!(all.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["swap_no", "swap_sure"]);
        press(&core, all[1].1.clone()).await.unwrap();
        over(&core).await;
        assert_eq!(bank.sent().len(), 2);
        assert!(buttons(&core).is_empty());
    });
}

/// Другой счёт: после смены ключа «ордера нет» ничего не значит — отказ, и второй кнопки нет.
#[test]
fn another_account_proves_nothing() {
    pressing(async {
        let (core, bank) = lost("770-press-key", false, Some(proof())).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        bank.st().account = Some("счёт-2");
        let e = press(&core, buttons(&core)[0].1.clone()).await.unwrap_err();
        assert!(e.contains("ключ биржи сменён"), "{e}");
        assert_eq!((bank.sent().len(), buttons(&core).len()), (1, 1));
    });
}

/// Человек подтвердил, обмен прошёл заново, а прежний ордер нашёлся: извещение с суммой и строка хронологии — один раз, учёт не изменён; строка о прежнем снята. Ордер мог быть и продажей, и покупкой:
/// 100 USDC по 0,9999 — это 99,99 USDT, а на 100 USDT по 1,0001 с шагом 0,1 куплено 99,9 USDC за 99,90999.
#[test]
fn old_order_found_after_the_new_one_is_told() {
    pressing(async {
        for (pair, back_sum, sums) in [(("USDC", "USDT"), "99.99", ": 100.00 USDC → 99.99 USDT (ордер "), (("USDT", "USDC"), "99.9", ": 99.91 USDT → 99.90 USDC (ордер ")] {
            let (core, bank) = lost_of(&format!("770-press-late-{}", pair.0), true, None, pair).await;
            // Деньги — до нажатия: новый обмен начнётся сразу. О прежнем биржа не отвечает, пока не исполнен новый и ещё немного.
            bank.put(pair.0, "100");
            bank.st().deaf = 2;
            insists(&core).await;
            over(&core).await;
            let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
            assert_eq!((bank.sent().len(), x.cash.as_ref().unwrap().priors.len(), back(&core, "a1").amount()), (2, 1, d(back_sum)));
            (bank.st().finds, bank.st().deaf) = (true, 0);
            until("нашёлся", &core, || !lines(&core, "всё-таки исполнился").is_empty()).await;
            until("строка снята", &core, || priors(&core) == 0).await;
            a_while().await;
            let told = lines(&core, "всё-таки исполнился");
            assert!(told.len() == 1 && told[0].contains("Прежний обмен на ") && told[0].contains(sums) && told[0].contains("в учёт сделки он не вошёл"), "{told:#?}");
            assert_eq!(back(&core, "a1").amount(), d(back_sum));
        }
    });
}

/// Биржа сроков не называет или «такого ордера нет» сказать не умеет, а ордер есть. Бот ищет его сам на каждом нажатии: не нашёл — вопрос человеку, со временем отправки; не ответила — позже; нашёл, хотя бы и
/// на втором, — второго обмена нет, и вторая кнопка снята.
#[test]
fn order_is_searched_before_every_question() {
    pressing(async {
        for known in [false, true] {
            let (core, bank) = lost(&format!("770-press-search-{known}"), true, known.then(proof)).await;
            bank.st().ask = Ask::NotKnown;
            // Фоновый поиск — раз в минуту: отвечает только нажатие.
            set(&core, "venue.order_poll_ms", Scope::Venue("mexc".into()), json!(60_000)).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            let codes = || buttons(&core).into_iter().map(|x| x.0).collect::<Vec<_>>();
            let e = press(&core, buttons(&core)[0].1.clone()).await.unwrap_err();
            assert!(e.contains("отправлен в ") && e.contains(" UTC, бот на бирже его не нашёл"), "{e}");
            assert_eq!(codes(), ["swap_no", "swap_sure"]);
            bank.st().deaf = 1;
            let e = press(&core, buttons(&core)[1].1.clone()).await.unwrap_err();
            assert!(e.contains("биржа не ответила об ордере"), "{e}");
            (bank.st().deaf, bank.st().finds) = (0, true);
            let e = press(&core, buttons(&core)[1].1.clone()).await.unwrap_err();
            assert!(e.contains("прежний ордер есть — n1"), "{e}");
            a_while().await;
            assert_eq!((bank.sent().len(), codes()), (1, vec!["swap_no".to_string()]));
        }
    });
}

/// Прежний ордер исполнился, чтение этого не увидело, человек сказал «не было»: денег на новый нет. О прежнем спрашивают при каждой такой остановке, а сбой повторяют сами. Чтение ожило — обмен снова ждёт
/// прежний, и его итог в учёте один раз; нового ордера не было.
#[test]
fn swap_without_money_looks_for_the_old_order() {
    pressing(async {
        for broken in [false, true] {
            let (core, bank) = lost(&format!("770-press-poor-{broken}"), true, None).await;
            insists(&core).await;
            until("денег нет", &core, || why(&core).contains("свободно 0 USDC")).await;
            a_while().await;
            assert_eq!((bank.sent().len(), priors(&core)), (1, 1));
            bank.put("USDC", "1");
            if broken {
                // Остановка новая, но биржа не отвечает: повтор — по паузе, а не по событию.
                bank.st().deaf = 1;
                core.inner.swaps.pairs();
                a_while().await;
                assert_eq!((bank.sent().len(), priors(&core)), (1, 1));
                (bank.st().deaf, bank.st().finds) = (0, true);
            } else {
                bank.st().finds = true;
                core.inner.swaps.pairs();
            }
            over(&core).await;
            a_while().await;
            assert_eq!((bank.sent().len(), priors(&core), back(&core, "a1").amount()), (1, 0, d("99.99")), "{broken}");
            assert_eq!(lines(&core, "прежний ордер всё-таки исполнился — нового ордера не будет, снова ждём прежний").len(), 1);
        }
    });
}

/// Прежний забрал 100, а на счёте лежат ещё 50 — чужих. Ордер на них не ставят, пока не спросят о прежнем: есть — обмен ждёт его, второго ордера нет; не было — ордер на 50 уходит.
#[test]
fn smaller_balance_asks_before_the_order() {
    pressing(async {
        for placed in [true, false] {
            let (core, bank) = lost(&format!("770-press-half-{placed}"), placed, None).await;
            bank.put("USDC", "0");
            insists(&core).await;
            until("денег нет", &core, || why(&core).contains("свободно 0 USDC")).await;
            a_while().await;
            let asked = bank.st().asked[1];
            bank.st().finds = true;
            bank.put("USDC", "50");
            core.inner.swaps.pairs();
            if placed {
                over(&core).await;
                a_while().await;
                assert_eq!((bank.sent(), back(&core, "a1").amount(), priors(&core)), (vec![d("100")], d("99.99"), 0));
            } else {
                until("ордер на 50", &core, || bank.sent().len() == 2).await;
                until("строка снята", &core, || priors(&core) == 0).await;
                a_while().await;
                assert_eq!(bank.sent(), [d("100"), d("50")]);
                assert_eq!(bank.st().asked[1], asked + 2, "перед ордером и после его итога");
            }
        }
    });
}

/// Прежнего правда не было, а денег нет: один вопрос на остановку — та же сумма второй раз не спрашивается. Деньги пришли — новый обмен идёт; после его итога о прежнем спросили ещё раз, и строка снята.
#[test]
fn every_stop_asks_once() {
    pressing(async {
        let (core, bank) = lost("770-press-stop", false, None).await;
        bank.put("USDC", "0");
        insists(&core).await;
        until("денег нет", &core, || why(&core).contains("свободно 0 USDC")).await;
        a_while().await;
        let asked = bank.st().asked[1];
        for _ in 0..3 {
            core.inner.swaps.pairs();
            a_while().await;
        }
        assert_eq!(bank.st().asked[1], asked, "сумма та же");
        bank.put("USDC", "1");
        core.inner.swaps.pairs();
        a_while().await;
        assert_eq!((bank.sent().len(), priors(&core)), (1, 1));
        assert_eq!(bank.st().asked[1], asked + 1, "сумма другая — остановка новая");
        bank.put("USDC", "100");
        core.inner.swaps.pairs();
        over(&core).await;
        until("строка снята", &core, || priors(&core) == 0).await;
        a_while().await;
        assert_eq!((bank.sent().len(), back(&core, "a1").amount()), (2, d("99.99")));
        assert_eq!(bank.st().asked[1], asked + 2);
        assert_eq!(lines(&core, "не нашёлся: его нет — бот больше не ищет").len(), 1);
    });
}

/// Перезапуск между нажатием и записью нового ордера: прежний записан в сделке, новый — один.
#[test]
fn restart_after_the_answer_places_one_order() {
    pressing(async {
        let (core, bank) = lost("770-press-restart", false, None).await;
        bank.put("USDC", "0");
        insists(&core).await;
        until("денег нет", &core, || why(&core).contains("свободно 0 USDC")).await;
        core.inner.deals.lock().unwrap().clear();
        restart(&core).await;
        assert_eq!(priors(&core), 1);
        bank.put("USDC", "100");
        core.inner.swaps.pairs();
        over(&core).await;
        until("строка снята", &core, || priors(&core) == 0).await;
        assert_eq!((bank.sent().len(), back(&core, "a1").amount()), (2, d("99.99")));
    });
}

/// Gate, KuCoin, MEXC, XT: общий поиск прячет сбой за «не найден». Прежний забрал 100, на счёте лежат ещё 50 — чужих, а биржа об ордерах не отвечает: ордера на 50 нет, сколько бы ни ждали. Ответила
/// прямо: нашёлся — обмен ждёт его; «такого нет» — ордер на 50 уходит.
#[test]
fn hidden_failure_does_not_spend_the_rest() {
    pressing(async {
        for placed in [true, false] {
            let (core, bank) = lost(&format!("770-own-half-{placed}"), placed, None).await;
            bank.put("USDC", "0");
            insists(&core).await;
            bank.st().own = Some(Ask::Fails);
            bank.put("USDC", "50");
            core.inner.swaps.pairs();
            until("проверяют прежний", &core, || why(&core).contains("прежний ордер проверяем ещё раз")).await;
            for _ in 0..3 {
                core.inner.swaps.pairs();
                a_while().await;
            }
            assert_eq!((bank.sent(), priors(&core)), (vec![d("100")], 1), "{}", why(&core));
            (bank.st().own, bank.st().finds) = (Some(Ask::Truth), true);
            core.inner.swaps.pairs();
            if placed {
                over(&core).await;
                a_while().await;
                assert_eq!((bank.sent(), back(&core, "a1").amount(), priors(&core)), (vec![d("100")], d("99.99"), 0));
            } else {
                until("ордер на 50", &core, || bank.sent().len() == 2).await;
                assert_eq!(bank.sent(), [d("100"), d("50")]);
            }
        }
    });
}

/// То же после итога нового обмена: сбой — строка о прежнем на месте; нашёлся — одно извещение; прямое «нет» или ответ с неизвестным кодом — строка снята, в хронологии почему.
#[test]
fn hidden_failure_keeps_the_old_order() {
    pressing(async {
        for (own, want) in [(Ask::Truth, "Деньги поменяны дважды, в учёт сделки он не вошёл"), (Ask::Absent, "не нашёлся: биржа такого ордера не знает"), (Ask::NotKnown, "не нашёлся: код 777: непонятно")] {
            let (core, bank) = lost(&format!("770-own-late-{own:?}"), true, None).await;
            bank.put("USDC", "100");
            // Пока новый обмен идёт, о прежнем не отвечает и общий поиск.
            bank.st().deaf = 2;
            insists(&core).await;
            over(&core).await;
            (bank.st().own, bank.st().deaf) = (Some(Ask::Fails), 0);
            a_while().await;
            a_while().await;
            assert_eq!((bank.sent().len(), priors(&core)), (2, 1));
            assert!(lines(&core, "Прежний ").is_empty());
            (bank.st().own, bank.st().finds) = (Some(own), true);
            until("строка снята", &core, || priors(&core) == 0).await;
            until("сказано", &core, || !lines(&core, want).is_empty()).await;
            a_while().await;
            assert_eq!(lines(&core, "Прежний ").len(), 1, "{:?}", lines(&core, "Прежний "));
            assert_eq!(back(&core, "a1").amount(), d("99.99"));
        }
    });
}

/// Нажатие: сбой, который общий поиск спрятал бы, — «спросить позже», второй кнопки нет; ответ без названного кода — вторая кнопка со словами биржи; ордер есть — отказ с его номером.
#[test]
fn hidden_failure_is_not_a_question() {
    pressing(async {
        let (core, bank) = lost("770-own-press", true, None).await;
        let codes = || buttons(&core).into_iter().map(|x| x.0).collect::<Vec<_>>();
        for (own, finds, want, shown) in [
            (Ask::Fails, false, "биржа не ответила об ордере", 1),
            (Ask::NotKnown, false, "бот на бирже его не нашёл: код 777: непонятно", 2),
            (Ask::Absent, false, "бот на бирже его не нашёл. ", 2),
            (Ask::Truth, true, "прежний ордер есть — n1", 1),
        ] {
            // Фоновый поиск его не видит: отвечает только нажатие.
            bank.st().own = Some(own);
            if finds {
                set(&core, "venue.order_poll_ms", Scope::Venue("mexc".into()), json!(60_000)).await;
                a_while().await;
            }
            bank.st().finds = finds;
            let e = press(&core, buttons(&core)[0].1.clone()).await.unwrap_err();
            assert!(e.contains(want), "{own:?}: {e}");
            assert_eq!(codes().len(), shown, "{own:?}");
        }
        assert_eq!(bank.sent().len(), 1);
    });
}

/// Новый обмен не начался: часть закрыл человек. Прежний ордер нашёлся — обмен был один: сказать, что учёт о нём не знает, а не «поменяны дважды».
#[test]
fn old_order_without_a_new_one_is_not_twice() {
    pressing(async {
        let (core, bank) = lost("770-press-closed", true, None).await;
        insists(&core).await;
        until("денег нет", &core, || why(&core).contains("свободно 0 USDC")).await;
        {
            let mut deals = core.inner.deals.lock().unwrap();
            let by = UsdtReturn::by_hand(d("100"), mexc(), v("bingx"), "тест".into(), None);
            arb::core::cash_return_parts::put(deals.get_mut("a1").unwrap(), by);
        }
        bank.st().finds = true;
        core.inner.swaps.pairs();
        until("строка снята", &core, || priors(&core) == 0).await;
        until("сказано", &core, || !lines(&core, "всё-таки исполнился").is_empty()).await;
        let told = lines(&core, "всё-таки исполнился");
        assert!(told.len() == 1 && told[0].contains("Нового обмена не было, а учёт сделки об этом не знает — сверьте остатки") && !told[0].contains("дважды"), "{told:#?}");
        assert_eq!(bank.sent().len(), 1);
    });
}

/// Новый ордер отправлен, а итог не узнан: о прежнем биржу не спрашивают — ни сразу, ни после перезапуска, строка на месте. Итог пришёл — ровно один вопрос. Раньше спросить мало: «не найден» снял бы строку,
/// пока новый ещё не исполнен, и обмен, вошедший следом, никто бы не заметил.
#[test]
fn old_order_waits_for_the_outcome_of_the_new_one() {
    pressing(async {
        for again in [false, true] {
            let (core, bank) = lost(&format!("770-press-order-{again}"), false, None).await;
            let old = bank.st().orders[0].1.client_id.clone().unwrap();
            let about = || bank.st().searched.iter().filter(|x| **x == old).count();
            bank.put("USDC", "100");
            bank.act(&[Act::Lost { placed: true }]);
            insists(&core).await;
            let asked = about();
            until("новый отправлен", &core, || bank.sent().len() == 2).await;
            a_while().await;
            assert_eq!((about(), priors(&core)), (asked, 1), "итога нового нет");
            if again {
                core.inner.deals.lock().unwrap().clear();
                restart(&core).await;
                a_while().await;
                assert_eq!((about(), priors(&core)), (asked, 1), "после перезапуска");
            }
            bank.st().finds = true;
            over(&core).await;
            until("строка снята", &core, || priors(&core) == 0).await;
            a_while().await;
            assert_eq!((about(), bank.sent().len(), back(&core, "a1").amount()), (asked + 1, 2, d("99.99")));
        }
    });
}
