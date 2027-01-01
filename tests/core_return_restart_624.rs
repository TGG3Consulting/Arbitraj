//! Файл: tests/core_return_restart_624.rs
//! Что делает: решение 624 — возврат USDT закрытой сделки, прерванный перезапуском (core/cash_return_state/restart.rs):
//! - приход уже привязан к переводу — «вернулись» без вопросов площадкам;
//! - по сохранённому хешу и ID; по номеру перевода у записи старой сборки; второй перезапуск посреди проверки;
//! - искать нечем или срок вышел — «не вернулись, мог уйти»; нового вывода нет ни в одном случае, кнопки «Перегнать» — тоже;
//! - карантин, поставленный этим переводом, снимается; о многих сделках — одно извещение.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/return_624_common (данные — там).

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Deal;
use arb::core::manual_cash::usdt_records;
use arb::core::quarantine;
use arb::core::types::ManualAction;
use replay_587_common::{Seek, Tape};
use return_624_common::{
    HASH, Trail, before, credited, ended, hidden_credit, mexc_row, not_returned, nothing_sent, notified, tape, up,
};
use sold_587_common::base::wait_entries;
use sold_587_common::{d, deal, press, wait_deal};
use usdt277_common::{USDT, usdt};

#[tokio::test]
async fn bound_credit_returns_without_asking_venues() {
    let path = before("r624claim", &["c1JCT"], Trail::Nothing).await;
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    // Приход записанного перевода, привязанный к выводу до остановки (так пишет venues/bsc_dex/wallet/deposit_log.rs).
    c.execute(
        "INSERT INTO deposit_log_claim(chain,token,wallet,tx,log_index,sender,withdrawal_id,deal,raw_amount)
         VALUES('56',?1,'w7',?2,0,'bingx','w587','c1JCTu','58690000000000000000')",
        [USDT.to_string(), HASH.to_string()],
    )
    .unwrap();
    drop(c);
    // Записей у площадок нет: спросили бы — ответа не было бы.
    let (core, _, cex, dex) = up(&path, 60, (Tape::default(), Tape::default())).await;
    let x = wait_deal(&core, "c1JCT", ended).await;
    assert_eq!((credited(&x), x.return_cost_usd, x.result_usd), (d("58.69"), Some(d("0.15")), Some(d("4.85"))));
    assert!(x.usdt_accepted.is_empty());
    assert!(cex.tape.seek.sought.lock().unwrap().is_empty());
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn saved_hash_survives_two_restarts_and_lifts_quarantine() {
    let path = before("r624hash", &["h1JCT"], Trail::Hash).await;
    let hidden = || (tape(":1"), hidden_credit());
    let (core, _, cex, dex) = up(&path, 60, hidden()).await;
    // Зачисления ещё не видно: «проверяем», записи с кнопками нет, «Перегнать» ничего не делает.
    let checking = |x: &Deal| x.usdt_accepted.first().is_some_and(|a| a.checking);
    let x = deal(&core, "h1JCT");
    assert!(checking(&x) && matches!(x.usdt_return, Some(UsdtReturn::Pending { .. })), "{:?}", x.usdt_return);
    assert!(usdt_records(&core, &x).is_empty());
    let said = press(&core, ManualAction::UsdtRetry { deal_id: "h1JCT".into(), not_sent: None, small: false }).await.unwrap();
    assert!(said.contains("проигнорирована"), "{said}");
    nothing_sent([&cex, &dex]);
    drop(core);
    // Второй перезапуск посреди проверки — то же, и второй строки в хронологии нет.
    let (core, j, cex, dex) = up(&path, 60, hidden()).await;
    let notes = deal(&core, "h1JCT").timeline.iter().filter(|(_, t)| t.contains("проверяем, дошёл ли")).count();
    assert_eq!((checking(&deal(&core, "h1JCT")), notes), (true, 1));
    let why = format!("h1JCTu: перевод USDT на bsc_dex — ответ о депозите не разобран: «{HASH}:1» — не хеш транзакции");
    quarantine::set(&core, &usdt(), Some(why));
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    let x = wait_deal(&core, "h1JCT", ended).await;
    assert_eq!((credited(&x), x.return_cost_usd), (d("58.69"), Some(d("0.15"))));
    assert_eq!(quarantine::reason(&core, &usdt()), None, "карантин этого перевода снят");
    assert_eq!(notified(&j, "USDT перегнаны", 1).await, 1);
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn old_record_is_found_by_transfer_number() {
    let path = before("r624old", &["o1JCT"], Trail::Nothing).await;
    let rows = vec![mexc_row("o1JCTu", d("58.84"), HASH, ":2")];
    let (core, _, cex, dex) = up(&path, 60, (Tape { seek: Seek { rows, ..Default::default() }, ..tape("") }, tape(""))).await;
    assert_eq!(credited(&wait_deal(&core, "o1JCT", ended).await), d("58.69"));
    assert_eq!(*cex.tape.seek.sought.lock().unwrap(), vec!["o1JCTu".to_string()]);
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn sent_without_hash_is_not_credited() {
    let path = before("r624nohash", &["w1JCT"], Trail::Nothing).await;
    // MEXC: status 7, а хеша ещё нет (вид записи — как у вывода в обработке: txId и transHash null).
    let mut row = mexc_row("w1JCTu", d("58.84"), HASH, "");
    (row["txId"], row["transHash"]) = (serde_json::Value::Null, serde_json::Value::Null);
    let sender = Tape { seek: Seek { rows: vec![row], ..Default::default() }, ..tape("") };
    let (core, _, cex, dex) = up(&path, 1, (sender, tape(""))).await;
    let why = not_returned(&wait_deal(&core, "w1JCT", ended).await);
    assert!(why.contains("ждём хеш вывода"), "{why}");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn not_proven_asks_human_once_for_all_deals() {
    let ids = ["n1JCT", "n2JCT", "n3JCT"];
    let path = before("r624none", &ids, Trail::Nothing).await;
    // Площадка по номеру перевода искать не умеет.
    let (core, j, cex, dex) = up(&path, 60, (tape(""), tape(""))).await;
    for id in ids {
        let x = wait_deal(&core, id, ended).await;
        let why = not_returned(&x);
        assert!(why.contains("не доказано") && why.contains(&format!("перевод {id}u")), "{why}");
        assert_eq!(usdt_records(&core, &x).len(), 1, "{id}: запись с кнопками своя");
        assert_eq!(wait_entries(&j, "core.usdt_not_returned", id, Duration::from_secs(5)).await.len(), 1);
    }
    assert_eq!(notified(&j, "Выручка не вернулась", 1).await, 1, "одно извещение на все сделки");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn deadline_ends_the_search() {
    let path = before("r624late", &["l1JCT"], Trail::Hash).await;
    let (core, _, cex, dex) = up(&path, 1, (tape(""), hidden_credit())).await;
    let why = not_returned(&wait_deal(&core, "l1JCT", ended).await);
    assert!(why.contains("не доказано"), "{why}");
    assert!(!deal(&core, "l1JCT").usdt_accepted[0].checking);
    nothing_sent([&cex, &dex]);
}
