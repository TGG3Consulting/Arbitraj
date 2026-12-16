//! Файл: tests/net_wallets_540.rs
//! Что делает: решение 540 (517 п. 7) — свои кошельки DEX у каждой сети в одном процессе, на настоящем ядре, настоящих
//! адаптерах BingX, MEXC и двух площадках DEX (bsc_dex, base_dex — тот же адаптер со своим id, без сети: используются
//! только вид площадки и маппинг) и SQLite во временной папке:
//! - новая база «BSC + Base»: у каждой сети свой кошелёк (строки «bingx@bsc_dex», «bingx@base_dex», «dex_dex@…»,
//!   «probe@…»); кошелёк одной сети другой не берётся; строки сети нет — отказ с причиной NO_WALLET и ключом строки;
//!   строка без сети в новой базе не привязывается; кошелёк, привязанный к одной сети, к строке другой — отказ;
//! - старая база (живая база BSC, BSC + Base в одном процессе): строка без сети — один кошелёк на все сети, как раньше.
//!
//! Ключей нет (кошелёк — только имя секрета, адреса не нужны).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (dex_account), arb::settings::accounts (net_rows), arb::venues. Моков нет.

mod t540_common;

use arb::core::dex_account::NO_WALLET;
use arb::core::types::DexAccountId;
use arb::settings::accounts::{ROW_DEX_DEX, ROW_PROBE, net_rows};
use t540_common::{ALL, pick, start, wallets};

#[tokio::test]
async fn new_base_each_network_has_own_wallets() {
    let (core, s) = start("new", true).await;
    let a = s.accounts();
    assert!(a.per_net());
    assert_eq!(net_rows::PROBE_AT, net_rows::key(ROW_PROBE, ""));
    let w = wallets(&s, &["BingX BSC", "BingX Base", "Циклы BSC", "Пробы Base"]).await;
    a.map_set("bingx@bsc_dex", Some(&w[0]), "тест")
        .await
        .unwrap();
    a.map_set("bingx@base_dex", Some(&w[1]), "тест")
        .await
        .unwrap();
    a.map_set("dex_dex@bsc_dex", Some(&w[2]), "тест")
        .await
        .unwrap();
    a.map_set("probe@base_dex", Some(&w[3]), "тест")
        .await
        .unwrap();
    let id = |i: usize| Ok(Some(DexAccountId(w[i].clone())));
    // У каждой сети — свой кошелёк биржи, в обе стороны.
    assert_eq!(pick(&core, "bingx", "bsc_dex").await, id(0));
    assert_eq!(pick(&core, "bsc_dex", "bingx").await, id(0));
    assert_eq!(pick(&core, "bingx", "base_dex").await, id(1));
    assert_eq!(pick(&core, "base_dex", "bingx").await, id(1));
    // Циклы: у BSC — свой кошелёк; у Base строки нет — отказ с причиной, кошелёк BSC не берётся.
    assert_eq!(pick(&core, "bsc_dex", "bsc_dex").await, id(2));
    let e = pick(&core, "base_dex", "base_dex").await.unwrap_err();
    assert!(
        e.contains("dex_dex@base_dex") && e.contains(NO_WALLET),
        "{e}"
    );
    // MEXC без строк — отказ в каждой сети; биржа ↔ биржа — без кошелька.
    let e = pick(&core, "mexc", "base_dex").await.unwrap_err();
    assert!(e.contains("mexc@base_dex") && e.contains(NO_WALLET), "{e}");
    assert_eq!(pick(&core, "mexc", "bingx").await, Ok(None));
    // Пробы: у Base — свой, у BSC строки нет — кошелька нет (пробы BSC не идут кошельком Base).
    let probe = |v: &str| a.with_wallet_at(v, None, |x| x.map(|x| x.id.clone()));
    assert_eq!(probe("base_dex"), Some(w[3].clone()));
    assert_eq!(probe("bsc_dex"), None);
    assert_eq!(a.row_at(ROW_PROBE, "bsc_dex"), None);
    // Строки площадки без сети и строки кошелька по сети.
    assert_eq!(
        a.rows_at("base_dex"),
        vec![
            ("bingx".into(), w[1].clone()),
            (ROW_PROBE.into(), w[3].clone())
        ]
    );
    assert_eq!(
        a.rows_of_at(&w[2], "bsc_dex"),
        vec![ROW_DEX_DEX.to_string()]
    );
    assert!(a.rows_of_at(&w[2], "base_dex").is_empty());
    // Строка без сети в новой базе не привязывается и не читается.
    let e = a
        .map_set("bingx", Some(&w[0]), "тест")
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("без сети"), "{e}");
    assert_eq!(a.row("bingx"), None);
    // Кошелёк сети BSC к строке сети Base — отказ; к строке своей сети — можно.
    let e = a
        .map_set("mexc@base_dex", Some(&w[0]), "тест")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("другой сети") && e.contains("bingx@bsc_dex"),
        "{e}"
    );
    assert_eq!(a.row("mexc@base_dex"), None);
    a.map_set("mexc@bsc_dex", Some(&w[0]), "тест")
        .await
        .unwrap();
    assert_eq!(pick(&core, "mexc", "bsc_dex").await, id(0));
    // Отвязка — всегда можно; после отвязки от всех строк BSC кошелёк можно отдать Base.
    a.map_set("mexc@bsc_dex", None, "тест").await.unwrap();
    a.map_set("bingx@bsc_dex", None, "тест").await.unwrap();
    let e = pick(&core, "bingx", "bsc_dex").await.unwrap_err();
    assert!(e.contains("bingx@bsc_dex"), "{e}");
    a.map_set("mexc@base_dex", Some(&w[0]), "тест")
        .await
        .unwrap();
    assert_eq!(pick(&core, "mexc", "base_dex").await, id(0));
}

#[tokio::test]
async fn old_base_one_wallet_for_all_networks_as_before() {
    let (core, s) = start("old", false).await;
    let a = s.accounts();
    assert!(!a.per_net());
    let w = wallets(&s, &["BingX", "Циклы"]).await;
    a.map_set("bingx", Some(&w[0]), "тест").await.unwrap();
    a.map_set(ROW_DEX_DEX, Some(&w[1]), "тест").await.unwrap();
    a.map_set(ROW_PROBE, Some(&w[0]), "тест").await.unwrap();
    let id = |i: usize| Ok(Some(DexAccountId(w[i].clone())));
    // Строка без сети — тот же кошелёк в обеих сетях, как раньше.
    for (b, sell) in [
        ("bingx", "bsc_dex"),
        ("base_dex", "bingx"),
        ("bingx", "base_dex"),
    ] {
        assert_eq!(pick(&core, b, sell).await, id(0));
    }
    assert_eq!(pick(&core, "bsc_dex", "bsc_dex").await, id(1));
    assert_eq!(pick(&core, "base_dex", "base_dex").await, id(1));
    // Причина без строки — прежний текст (строка без сети).
    let e = pick(&core, "mexc", "base_dex").await.unwrap_err();
    assert_eq!(e, format!("mexc: {NO_WALLET}"));
    // Пробы — общая строка в обеих сетях; строки — все, как rows().
    for v in ALL {
        assert_eq!(
            a.with_wallet_at(v, None, |x| x.map(|x| x.id.clone())),
            Some(w[0].clone())
        );
        assert_eq!(a.rows_at(v), a.rows());
        assert_eq!(a.rows_of_at(&w[0], v), a.rows_of(&w[0]));
    }
    // Один кошелёк на нескольких строках — можно, как раньше (предупреждение «деньги смешиваются»).
    a.map_set("mexc", Some(&w[0]), "тест").await.unwrap();
    assert_eq!(pick(&core, "mexc", "base_dex").await, id(0));
}
