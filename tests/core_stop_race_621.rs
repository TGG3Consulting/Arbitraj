//! Файл: tests/core_stop_race_621.rs
//! Что проверяет: решение 621, правки критики — гонки и перезапуск (данные — tests/stop_621_common):
//! - круг поиска между выходом из ожидания и остановкой сделки: запись на месте, сообщения нет, потом внесено один раз;
//! - два нажатия сразу: одно принято, второе — отказ, след вывода цел;
//! - вывод отклонён после выхода: монеты на отправителе, продажа снова доступна, карантин этого перевода снят;
//! - процесс умер посреди перевода: новый запуск сам ищет приход и вносит один раз, до прихода продажа закрыта;
//! - обычный конец перевода строки в базе не оставляет;
//! - остановленная с монетами в пути: на отправителе у других сделок не вычитается, на получателе — «неясно».
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/stop_621_common.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod stop_621_common;
mod usdt277_common;
mod usdt_return_common;

use std::path::Path;
use std::time::Duration;

use arb::core::cash_transfer::find::round;
use arb::core::deal::Step;
use arb::core::manual_own::stop_book::place;
use arb::core::remain_others::on_account;
use arb::core::types::ManualAction;
use replay_587_common::Tape;
use replay_587_common::shop::Status;
use stop_621_common::{Case, LONG, begin, d, send, stuck, tape};
use usdt_return_common::{dir, entries};
use usdt277_common::v;

const LINE: &str = "сделка остановлена — продайте кнопкой";

/// Внесено один раз: монеты на получателе, записи нет, ни ордера, ни второго вывода.
fn booked(c: &Case, asked: (usize, usize)) {
    let x = c.deal();
    assert_eq!((x.step, x.at.clone(), x.transit_to.clone(), x.qty), (Step::Halted, v("bsc_dex"), None, d("9.8")));
    assert_eq!((x.transfers.len(), place(c.id), c.asked()), (2, None, asked));
}

#[tokio::test]
async fn coins_found_before_the_deal_is_halted_are_not_lost() {
    let mut c = stuck(&dir("621window"), "r1CAKE", tape(true)).await;
    c.stop().await;
    // Круг ожидания вышел, а шаг в учёте ещё «Перевод»: монеты уже пришли.
    assert_eq!(c.deal().step, Step::Transfer);
    c.land().await;
    round(&c.core);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(entries(&c.journal, "core.transfer_stop", "пришли").await.is_empty(), "говорить рано");
    assert_eq!((place(c.id), c.rows().await.len()), (Some(v("bsc_dex")), 1), "запись на месте");
    c.halt().await;
    c.arrive(LINE).await;
    booked(&c, (0, 1));
}

#[tokio::test]
async fn two_presses_at_once_keep_the_trace() {
    let mut c = stuck(&dir("621twice"), "r2CAKE", tape(true)).await;
    let yes = || ManualAction::StopTransferWait { deal_id: c.id.into(), sure: true };
    let (a, b) = tokio::join!(c.press(yes()), c.press(yes()));
    let refused = [a, b].into_iter().filter_map(Result::err).collect::<Vec<_>>();
    assert!(refused.len() == 1 && refused[0].contains("уже прекращается"), "{refused:?}");
    let e = tokio::time::timeout(LONG, &mut c.task).await.unwrap().unwrap().unwrap_err();
    assert!(e.outcome_unknown(), "{e}");
    assert_eq!((place(c.id), c.rows().await.len()), (Some(v("bsc_dex")), 1), "след первого нажатия цел");
}

#[tokio::test]
async fn rejection_after_the_exit_returns_coins_to_the_sender() {
    let cex = Tape { status: Status::Pending.into(), ..tape(true) };
    let mut c = stuck(&dir("621back"), "r3CAKE", cex).await;
    assert!(c.quarantine().unwrap().starts_with("r3CAKE: перевод "), "карантин поставил медленный перевод");
    c.stop().await;
    c.halt().await;
    // Решение 621-4: пока монеты в пути, у другой сделки на отправителе они не вычитаются.
    let mut other = c.deal();
    (other.id, other.transit_to) = ("r3otherCAKE".into(), None);
    let here = on_account(&c.core, &other, &v("bingx"));
    assert!(here.deals.is_empty() && here.leaving.is_empty() && here.unclear.is_empty(), "{here:?}");
    assert_eq!(on_account(&c.core, &other, &v("bsc_dex")).unclear, vec![c.id.to_string()]);
    *c.cex.tape.status.lock().unwrap() = Status::Rejected;
    c.search("перевода не было").await;
    assert_eq!(entries(&c.journal, "core.transfer_stop", "карантин монеты снят").await.len(), 1);
    assert!(c.quarantine().is_none(), "вывода не было — карантин снят");
    let x = c.deal();
    assert_eq!((x.step, x.at.clone(), x.transit_to.clone(), x.qty), (Step::Halted, v("bingx"), None, d("10")));
    assert_eq!((place(c.id), c.closed("sell_now"), c.asked()), (None, None, (0, 1)));
}

/// Копия баз на этот миг — то, что останется на диске, если процесс умер.
fn copy(from: &Path, to: &Path) {
    for f in ["t.sqlite", "ledger.sqlite", "wallet_state.sqlite"] {
        if from.join(f).exists() {
            let c = rusqlite::Connection::open(from.join(f)).unwrap();
            c.busy_timeout(Duration::from_secs(5)).unwrap();
            c.execute("VACUUM INTO ?1", [to.join(f).to_str().unwrap()]).unwrap();
        }
    }
}

#[tokio::test]
async fn restart_in_the_middle_of_the_transfer_finds_the_coins() {
    let (path, next) = (dir("621dead"), dir("621alive"));
    let c = stuck(&path, "r4CAKE", tape(true)).await;
    let r = c.rows().await.remove(0);
    assert!(!r.stopped && r.clue.tx.is_some(), "след с хешем — в базе до нажатия: {r:?}");
    copy(&path, &next);
    c.task.abort();
    let _ = c.task.await;
    let (core, cex, journal) = begin(&next, (tape(true), tape(false))).await;
    let c = Case { core, cex, journal, task: tokio::spawn(async { Ok(()) }), id: "r4CAKE" };
    assert_eq!((c.deal().step, place(c.id)), (Step::Halted, Some(v("bsc_dex"))));
    // Вывод из базы занят: такой же новый вывод его запись не получит.
    assert_eq!(arb::gateway::own_op::one(&v("bingx"), "другой", "cake", vec!["w587".into()]).unwrap(), None);
    assert!(c.closed("sell_now").unwrap().contains("в пути"));
    assert!(c.press(ManualAction::SellHalted { deal_id: c.id.into(), net: None }).await.unwrap_err().contains("в пути"));
    c.arrive(LINE).await;
    booked(&c, (0, 0));
}

#[tokio::test]
async fn ordinary_transfer_leaves_no_row() {
    let mut c = send(&dir("621plain"), "r5CAKE", (tape(true), tape(true))).await;
    tokio::time::timeout(LONG, &mut c.task).await.unwrap().unwrap().unwrap();
    // Удаление строки — без ожидания коммита.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(c.rows().await.is_empty() && place(c.id).is_none());
}
