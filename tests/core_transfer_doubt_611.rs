//! Файл: tests/core_transfer_doubt_611.rs
//! Что делает: решение 611 — «перевод мог уйти» у возврата USDT: признак — поле записи, а не слова причины. На настоящем
//! ядре (SQLite во временной папке, площадок в реестре нет — новая попытка точно ничего не отправляет), сделка — живая DOGE:
//! - кнопка «Не ушёл — перегнать» по полю; старая запись без поля — по словам причины;
//! - второе подтверждение называет сумму, откуда и куда; без него и со старой меткой ядро отказывает;
//! - новая неудача и перезапуск признак не снимают, «Перегнано вручную» снимает;
//! - площадка вывод приняла, процесс упал до записи итога — это в причине и пока он не выяснен, «Перегнать» второго не шлёт (решение 624).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/usdt_return_common.

mod usdt_return_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_accepted::mark;
use arb::core::cash_return_parts::put;
use arb::core::cash_return_state::{UsdtReturn, Why, doubt, mark_not_returned};
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual_cash::usdt_records;
use arb::core::types::{CommandSource, ManualAction, ManualCommand, ManualRecord, VenueId};
use rust_decimal::Decimal;
use usdt_return_common::{dir, doge, start, wait_state};

fn sum() -> Decimal {
    Decimal::new(8310, 2)
}

fn mexc() -> VenueId {
    VenueId("mexc".into())
}

fn deal(core: &Core, id: &str) -> Deal {
    core.deals().into_iter().find(|x| x.id == id).unwrap()
}

/// Запись «не вернулись» на экране (та же — в Telegram).
fn record(core: &Core, id: &str) -> ManualRecord {
    usdt_records(core, &deal(core, id)).remove(0)
}

fn title(core: &Core, id: &str) -> String {
    record(core, id).button("usdt_retry").unwrap().title.clone()
}

/// Закрытая DOGE: возврат 83.10 USDT mexc → bingx «идёт».
async fn going(core: &Core, id: &str) {
    let mut x = doge(id);
    x.step = Step::Closed;
    let to = VenueId("bingx".into());
    put(&mut x, UsdtReturn::Pending { amount: sum(), from: mexc(), to, cur: None, no: None, unasked: false });
    save(core, &x).await;
}

async fn press(core: &Core, action: ManualAction) -> Result<String, String> {
    let (source, by) = (CommandSource::Ui, Some("тест".into()));
    core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
}

/// Ждёт причину новой неудачной попытки «Перегнать».
async fn failed_again(core: &Core, id: &str) -> String {
    let again = |s: &UsdtReturn| matches!(s, UsdtReturn::NotReturned { why, .. } if why.starts_with("«Перегнать»"));
    match wait_state(core, id, Duration::from_secs(10), again).await {
        Some(UsdtReturn::NotReturned { why, .. }) => why,
        other => panic!("ждали «не вернулись», а {other:?}"),
    }
}

#[tokio::test]
async fn field_decides_not_words() {
    let (core, _) = start(&dir("611field"), None).await;
    let cases = [
        ("a1DOGE", "без подсказки", Some(true), "Не ушёл — перегнать"),
        ("a2DOGE", "перевод мог уйти", Some(false), "Перегнать"),
        ("a3DOGE", "проверьте, ушёл ли перевод", None, "Не ушёл — перегнать"),
        ("a4DOGE", "отказ площадки", None, "Перегнать"),
    ];
    for (id, why, maybe_sent, button) in cases {
        let mut x = doge(id);
        x.step = Step::Closed;
        let (amount, at, why) = (sum(), mexc(), why.to_string());
        put(&mut x, UsdtReturn::NotReturned { result_at_failure: None, amount, at, why, maybe_sent, cur: None, no: None });
        save(&core, &x).await;
        assert_eq!(title(&core, id), button, "{id}");
        assert_eq!(record(&core, id).button("usdt_retry").unwrap().second.is_some(), button != "Перегнать", "{id}");
    }
}

#[tokio::test]
async fn second_question_and_mark_survive_failure_and_restart() {
    let path = dir("611sticky");
    let (core, _) = start(&path, None).await;
    going(&core, "b1DOGE").await;
    mark_not_returned(&core, "b1DOGE", sum(), &mexc(), Why::maybe("ответа площадки нет")).await;
    let first = ManualAction::UsdtRetry { deal_id: "b1DOGE".into(), not_sent: None, small: false };
    let ask = record(&core, "b1DOGE").second(&first).expect("второе подтверждение");
    let (from, to) = (arb::notify::human::venue("mexc"), arb::notify::human::venue("bingx"));
    for part in ["83.1", &from, &to] {
        assert!(ask.question.contains(part), "{part}: {}", ask.question);
    }
    // Одного подтверждения мало: деньги не двигаются, запись прежняя.
    let e = press(&core, first.clone()).await.unwrap_err();
    assert!(e.contains("второй раз"), "{e}");
    assert!(matches!(deal(&core, "b1DOGE").usdt_return, Some(UsdtReturn::NotReturned { .. })));
    // Подтверждено дважды: попытка не ушла (площадки нет) — признак остаётся.
    press(&core, ask.action.clone()).await.unwrap();
    let why = failed_again(&core, "b1DOGE").await;
    assert!(why.contains("прошлый перевод мог уйти"), "{why}");
    assert_eq!(title(&core, "b1DOGE"), "Не ушёл — перегнать");
    // Старое подтверждение к новой записи не относится.
    assert!(press(&core, ask.action).await.is_err());
    drop(core);
    let (core, _) = start(&path, None).await;
    assert_eq!(title(&core, "b1DOGE"), "Не ушёл — перегнать");
    assert!(press(&core, first).await.is_err());
    press(&core, ManualAction::UsdtReturnedManually { deal_id: "b1DOGE".into(), usdt: None }).await.unwrap();
    let x = deal(&core, "b1DOGE");
    assert!(x.usdt_doubt.is_empty() && matches!(x.usdt_return, Some(UsdtReturn::Manual { .. })));
}

#[tokio::test]
async fn accepted_transfer_stays_in_reason() {
    let path = dir("611accepted");
    let (core, _) = start(&path, None).await;
    going(&core, "c1DOGE").await;
    going(&core, "c2DOGE").await;
    // Площадка вывод приняла; итог не записан — «падение».
    mark(&core, "c1DOGEu", &mexc(), sum(), Default::default()).await;
    drop(core);
    let (core, _) = start(&path, None).await;
    // Решение 624: с принятым выводом сначала «проверяем»; спросить некого — «не вернулись».
    wait_state(&core, "c1DOGE", Duration::from_secs(10), |s| matches!(s, UsdtReturn::NotReturned { .. })).await;
    let why = |id: &str| match deal(&core, id).usdt_return {
        Some(UsdtReturn::NotReturned { why, .. }) => why,
        other => panic!("{id}: {other:?}"),
    };
    assert!(why("c1DOGE").contains("площадка вывод приняла (перевод c1DOGEu)"), "{}", why("c1DOGE"));
    assert!(!why("c2DOGE").contains("приняла") && why("c2DOGE").contains(doubt::CHECK), "{}", why("c2DOGE"));
    let not_sent = Some(doubt::token(&deal(&core, "c1DOGE"), &mexc()));
    // Решение 624: о прошлом выводе не ответил никто — второго нет, и принятый вывод не забыт.
    let refused = press(&core, ManualAction::UsdtRetry { deal_id: "c1DOGE".into(), not_sent, small: false }).await.unwrap_err();
    assert!(refused.contains("не выяснен"), "{refused}");
    assert!(why("c1DOGE").contains("площадка вывод приняла (перевод c1DOGEu)"), "{}", why("c1DOGE"));
    assert_eq!(deal(&core, "c1DOGE").usdt_accepted.len(), 1);
}
