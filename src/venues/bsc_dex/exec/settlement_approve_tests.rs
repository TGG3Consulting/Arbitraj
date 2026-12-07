//! Файл: venues/bsc_dex/exec/settlement_approve_tests.rs
//! Что делает: решение Тиграна 28.11.2026 — разрешение денежного шага круга. Имя части шага по записанным calldata
//! approve USDC в сети Base (сумма в имя не входит, сброс до нуля — своя часть); запись части шага до отправки,
//! запрет второй отправки той же части после «перезапуска» (новое открытие SQLite); ключ самого шага при этом
//! свободен для транзакции обмена; вне шага — работа как есть.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/data/first_run_dex_2026-11-26/quickswap_base.json (calldata approve, eth_call Base),
//! tests/data/base_settlement_target_buy.json (настоящие хеш и nonce транзакции Base как идентификаторы),
//! exec/settlement_approve.rs (approval_part), gateway/settlement_intent.rs (part, part_prior), storage/db.rs.
//! Настройки: нет; сетевых запросов нет.

use super::settlement_approve::approval_part;
use crate::core::types::{Asset, ChainId, Side, TradeRequest, VenueId};
use crate::gateway::{pending::PendingRef, settlement_intent as intent};
use crate::storage::db::Db;
use alloy_primitives::{Address, Bytes};
use rust_decimal::Decimal;

/// Записанные вызовы approve(spender, amount) USDC Base: (контракт, calldata). Ошибок нет (паника теста).
fn recorded() -> Vec<(Address, Bytes)> {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/quickswap_base.json"
    ))
    .unwrap();
    v["markets"][0]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let call = &c["calls"][2];
            (
                call["to"].as_str().unwrap().parse().unwrap(),
                call["data"].as_str().unwrap().parse().unwrap(),
            )
        })
        .collect()
}

#[test]
fn approval_part_names_the_spender_not_the_amount() {
    let calls = recorded();
    assert!(calls.len() >= 2);
    // Один контракт и spender, суммы разные.
    assert_eq!(calls[0].0, calls[1].0);
    assert_ne!(calls[0].1, calls[1].1);
    let a = approval_part(calls[0].0, &calls[0].1);
    assert_eq!(a, approval_part(calls[1].0, &calls[1].1));
    assert!(a.contains("095ea7b3") && a.ends_with("/set"));
    // Сброс до нуля (dex.approve_reset_tokens) — отдельная транзакция, своя часть.
    let mut reset = calls[0].1.to_vec();
    reset[36..68].fill(0);
    let r = approval_part(calls[0].0, &reset);
    assert_ne!(a, r);
    assert!(r.ends_with("/reset"));
}

#[tokio::test]
async fn approval_is_its_own_step_part_and_is_never_sent_twice() {
    let row: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/data/base_settlement_target_buy.json"
    ))
    .unwrap();
    let hash = row["transaction_hash"].as_str().unwrap();
    let nonce =
        u64::from_str_radix(row["nonce"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    let (to, data) = recorded().remove(0);
    let part = approval_part(to, &data);
    let folder = std::env::temp_dir().join(format!(
        "arb-settlement-approve-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("journal.sqlite");
    let req = TradeRequest {
        venue: VenueId("base_dex".into()),
        asset: Asset {
            chain: Some(ChainId("base".into())),
            contract: Some(
                "0x4200000000000000000000000000000000000006"
                    .parse()
                    .unwrap(),
            ),
            ticker: "WETH".into(),
        },
        side: Side::Buy,
        qty: Decimal::ONE,
        worst_price: Decimal::ONE,
        deal_id: hash.into(),
        route: None,
        exit_position: false,
        remeasure: None,
    };
    let action = intent::Request::Order(Box::new(req));
    let step = format!("target-order/{hash}");
    let marker = PendingRef {
        nonce: Some(nonce),
        venue_ref: Some(hash.into()),
        ..Default::default()
    };
    // Вне шага: части нет, работа идёт как есть.
    assert!(intent::part_prior(&part).await.unwrap().is_none());
    assert!(!intent::part(&part, async { intent::active() }).await);
    {
        let db = Db::open(&file).unwrap();
        intent::scope(&db, &step, action.clone(), async {
            assert!(intent::part_prior(&part).await.unwrap().is_none());
            // nonce и хеш разрешения — в журнал до отправки, под частью шага.
            intent::part(&part, async {
                assert_eq!(
                    intent::current_key().as_deref(),
                    Some(format!("{step}/{part}").as_str())
                );
                intent::before_send(&marker).await
            })
            .await
            .unwrap();
            assert_eq!(intent::current_key().as_deref(), Some(step.as_str()));
        })
        .await;
        // Ключ шага свободен для обмена.
        assert!(intent::load(&db, &step).await.unwrap().is_none());
    }
    {
        // «Перезапуск»: новое открытие журнала — часть найдена, повторная запись проигрывает.
        let db = Db::open(&file).unwrap();
        intent::scope(&db, &step, action.clone(), async {
            let prior = intent::part_prior(&part).await.unwrap().unwrap();
            assert_eq!(prior.lookup, marker);
            assert!(prior.result.is_none());
            assert!(
                intent::part(&part, intent::before_send(&marker))
                    .await
                    .is_err()
            );
            // Обмен шага пишется под ключом шага.
            intent::before_send(&marker).await.unwrap();
        })
        .await;
        assert_eq!(
            intent::load(&db, &step).await.unwrap().unwrap().lookup,
            marker
        );
    }
    std::fs::remove_dir_all(folder).unwrap();
}
