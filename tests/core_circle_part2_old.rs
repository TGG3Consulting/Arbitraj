//! Файл: tests/core_circle_part2_old.rs
//! Что проверяет: решение 516, шаг 4, часть 2 — исполнение денежного круга удалено, а старая база загружается без
//! ошибок (требование решения 518 п. 6). На записанных сделках 01–05.11 (tests/data/report_2026-11-05/deals.csv, формат
//! tests/report_common, суммы — из записи, новых не придумано):
//! 1. Закрытые сделки со старыми ключами круга в плане (settlement_cycle — поручение, settlement_rest — позиция остатка,
//!    funding_recovery — решение 515, ledger_rate — курс цикла) загружаются байт в байт как сохранены.
//! 2. Открытая сделка с поручением settlement_cycle (шаг «перевод») не прерывается перезапуском и не возобновляется —
//!    остаётся как записана (решение по записи — за владельцем).
//! 3. Строки core_state видов settlement_action (журнал шагов круга — формат gateway/settlement_intent.rs Entry),
//!    base_settlement_action, settlement_path и settlement_manual_part больше никто не читает: загрузка с ними не падает,
//!    строки не удаляются.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (persist, Core::deals), arb::gateway (settlement_intent, pending), tests/report_common.
//! Моков нет.

mod report_common;

use arb::core::deal::Step;
use arb::core::persist;
use arb::gateway::pending::PendingRef;
use arb::gateway::settlement_intent::{Entry, Request};
use arb::storage::db::Db;
use report_common::{dir, old_format, start};
use rust_decimal::Decimal;
use serde_json::json;

#[tokio::test]
async fn old_circle_records_load_and_stay_untouched() {
    let p = dir("circle-part2-load");
    let mut deals = old_format();
    deals[0].plan = json!({"settlement_cycle": {"market": {"cex": "mexc", "quote": "USDT"}, "quote_cap": "10"}});
    deals[1].plan = json!({"settlement_rest_of": deals[0].id, "funding_recovery": {"attempt": 1, "code": "WithdrawLocked", "signer": "k"}});
    deals[2].plan = json!({"settlement_rest": format!("{}s", deals[0].id)});
    deals[3].plan = json!({"ledger_rate": "0.9998"});
    // Открытая сделка круга: монета куплена, шаг «перевод».
    deals[4].plan = json!({"settlement_cycle": {"market": {"cex": "bingx", "quote": "USDT"}, "quote_cap": "10"}});
    deals[4].step = Step::Transfer;
    deals[4].result_usd = None;
    deals[4].qty = Decimal::ONE;
    let open_id = deals[4].id.clone();
    let action = Entry::prepared(
        Request::Withdrawal(Box::new(arb::core::types::WithdrawRequest {
            venue: deals[4].direction.buy_on.clone(),
            asset: deals[4].direction.asset.clone(),
            network: "BSC".into(),
            amount: Decimal::ONE,
            address: String::new(),
            deal_id: open_id.clone(),
        })),
        PendingRef::withdraw("w1"),
    );
    let rows = vec![
        (
            "settlement_action",
            format!("{open_id}w"),
            serde_json::to_string(&action).unwrap(),
        ),
        (
            "base_settlement_action",
            format!("{open_id}f"),
            serde_json::to_string(&action).unwrap(),
        ),
        (
            "settlement_path",
            format!("{open_id}r"),
            json!({"plan": {"deal": open_id}}).to_string(),
        ),
        (
            "settlement_manual_part",
            format!("{open_id}@base_dex"),
            "{\"pm\":{}}".to_string(),
        ),
    ];
    let db_path = p.join("t.sqlite");
    {
        let db = Db::open(&db_path).unwrap();
        for d in &deals {
            persist::save_deal(&db, d).await.unwrap();
        }
        for (kind, id, body) in rows.clone() {
            db.ledger()
                .write(move |c| {
                    c.execute(
                        "INSERT INTO core_state (kind, id, body, updated_at) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![kind, id, body, "t"],
                    )
                    .map(|_| ())
                })
                .await
                .unwrap();
        }
    }
    let (core, _) = start(&p).await;
    let got = core.deals();
    assert_eq!(got.len(), deals.len());
    for d in &deals {
        let g = got.iter().find(|x| x.id == d.id).expect("сделка загружена");
        assert_eq!(
            serde_json::to_value(g).unwrap(),
            serde_json::to_value(d).unwrap(),
            "{}",
            d.id
        );
    }
    let open = got.iter().find(|x| x.id == open_id).unwrap();
    assert_eq!(
        open.step,
        Step::Transfer,
        "открытая сделка круга не прервана"
    );
    // Строки старых видов на месте — данные не удаляются.
    let db = Db::open(&db_path).unwrap();
    let n: i64 = db
        .ledger()
        .write(|c| {
            c.query_row(
                "SELECT count(*) FROM core_state WHERE kind IN ('settlement_action','base_settlement_action','settlement_path','settlement_manual_part')",
                [],
                |r| r.get(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(n, rows.len() as i64);
}
