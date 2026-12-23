//! Файл: tests/core_gas_record_611.rs
//! Что делает: решение 611 — «Купить газ»: перед покупкой и перед выводом база подтверждает запись «исход неизвестен», поэтому
//! падение посреди шага не даёт купить или вывести второй раз. Настоящее ядро и wallet_state.sqlite во временной папке:
//! - шаг начат, процесс упал — после запуска исход неизвестен, «Купить газ» и «Повторить вывод» отказывают до «Проверено, снять»;
//! - база не приняла запись — шаг не начинается;
//! - записи прежней сборки («покупка», «вывод») читаются как неизвестный исход, «куплено» — как «Повторить вывод».
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/usdt_return_common.

mod usdt_return_common;

use std::path::Path;

use arb::core::Core;
use arb::core::gas_buy::{Buy, Stage, confirm, current, restore};
use arb::core::gas_buy_store::{load, save_now};
use arb::core::types::{CommandSource, ManualAction, ManualCommand, VenueId};
use rust_decimal::Decimal;
use usdt_return_common::{dir, start};

/// Кошелёк `w`: куплено 0.01 монеты газа, вывод отклонён. Числа — параметр теста.
async fn bought(core: &Core, w: &str) {
    write(core, w, Stage::WithdrawFailed(Decimal::new(1, 2))).await;
    restore(core).await;
}

async fn write(core: &Core, w: &str, stage: Stage) {
    let b = Buy { cex: VenueId("bingx".into()), usdt: Decimal::TEN, stage, busy: false };
    save_now(core, w, &b).await.unwrap();
}

async fn press(core: &Core, action: ManualAction) -> Result<String, String> {
    let (source, by) = (CommandSource::Ui, Some("тест".into()));
    core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
}

/// Обе кнопки, которые двигают деньги.
fn money(w: &str) -> [ManualAction; 2] {
    let (dex, wallet, cex) = ("bsc_dex".to_string(), w.to_string(), "bingx".to_string());
    [
        ManualAction::BuyGas { dex: dex.clone(), wallet: wallet.clone(), cex: cex.clone(), usdt: "10".into() },
        ManualAction::RetryGasWithdraw { dex, wallet, cex },
    ]
}

/// Файл состояния кошельков: запрос.
fn sql(path: &Path, text: &str) {
    let c = rusqlite::Connection::open(path.join("wallet_state.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(text).unwrap();
}

#[tokio::test]
async fn crash_inside_step_is_unknown_outcome() {
    let path = dir("611gas");
    let q = Decimal::new(1, 2);
    for (w, now, doubt) in [
        ("w611a", Stage::Buying, Stage::BuyUnknown),
        ("w611b", Stage::Withdrawing, Stage::WithdrawUnknown(q)),
    ] {
        let (core, _) = start(&path, None).await;
        bought(&core, w).await;
        confirm(&core, w, now.clone(), doubt.clone()).await.unwrap();
        assert_eq!(current(w).unwrap().stage, now, "на экране — шаг идёт");
        // «Падение» здесь: дальше — второй запуск на той же базе.
        let (core, _) = start(&path, None).await;
        assert_eq!(current(w).unwrap().stage, doubt);
        for a in money(w) {
            let e = press(&core, a).await.unwrap_err();
            assert!(e.contains("Проверено, снять"), "{w}: {e}");
        }
        press(&core, ManualAction::GasBuyChecked { wallet: w.into() }).await.unwrap();
        assert!(current(w).is_none(), "{w}");
    }
}

#[tokio::test]
async fn no_record_no_step() {
    let path = dir("611gasdb");
    let (core, _) = start(&path, None).await;
    bought(&core, "w611c").await;
    sql(&path, "CREATE TRIGGER stop_611 BEFORE INSERT ON core_state WHEN NEW.kind = 'gas_buy' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END");
    let e = confirm(&core, "w611c", Stage::Withdrawing, Stage::WithdrawUnknown(Decimal::ONE)).await.unwrap_err();
    assert!(e.contains("база не приняла запись"), "{e}");
    let kept = load(&core).await.unwrap();
    assert!(matches!(kept["w611c"].stage, Stage::WithdrawFailed(_)), "{:?}", kept["w611c"]);
}

#[tokio::test]
async fn records_of_previous_build_are_read_as_unknown() {
    let (core, _) = start(&dir("611gasold"), None).await;
    for (w, was, now) in [
        ("w611d", Stage::Buying, Stage::BuyUnknown),
        ("w611e", Stage::Withdrawing, Stage::WithdrawUnknown(Decimal::ZERO)),
        ("w611f", Stage::Bought(Decimal::ONE), Stage::WithdrawFailed(Decimal::ONE)),
    ] {
        write(&core, w, was).await;
        assert_eq!(load(&core).await.unwrap()[w].stage, now, "{w}");
    }
}
