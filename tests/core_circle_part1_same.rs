//! Файл: tests/core_circle_part1_same.rs
//! Что проверяет: решение 03.12.2026 (шаг 4, часть 1) — удаление «Ручного управления» конверсии денежного круга и
//! возврата выручки кругом не меняет BSC и не ломает старую базу. На 400 записанных сделках 01–05.11
//! (tests/data/report_2026-11-05/deals.csv, BingX / MEXC / KuCoin / Gate ↔ bsc_dex):
//! 1. Оценка остановленной сделки для итога дня (daily_value::estimate). Старый код уходил в ветку круга только при ключе
//!    плана «settlement_convert_miss»; у записанных сделок его нет — итог тот же, что был. И со старым ключом в плане
//!    (сделка из старой базы) теперь — та же обычная ветка, без паники.
//! 2. Загрузка учёта при запуске (ledger_load.rs без settlement_part_checkpoint::apply_saved): закрытые сделки со
//!    старыми ключами круга в плане (settlement_cycle, settlement_convert_miss, usdt_convert_miss) и строка core_state
//!    вида «settlement_manual_part», которую больше никто не читает, — все сделки загружены, каждая байт в байт как
//!    сохранена. Старый apply_saved при пустой таблице ничего не менял (ранний выход) — значит и до, и после одинаково.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (daily_value, persist, Core::deals), tests/report_common. Моков нет.

mod report_common;

use arb::core::daily_value::estimate;
use arb::core::persist;
use arb::storage::db::Db;
use report_common::{dir, old_format, recorded, start};
use rust_decimal::Decimal;
use serde_json::json;

/// Ключ отметки «конверсия не прошла» в плане сделки (settlement_convert_miss.rs MARK).
const MARK: &str = "settlement_convert_miss";
/// Ключ отметок частей возврата (удалённый settlement_convert_part.rs PARTS).
const PARTS: &str = "usdt_convert_miss";

#[test]
fn daily_estimate_on_recorded_deals_is_the_ordinary_branch() {
    let deals = recorded("e");
    assert_eq!(deals.len(), 400);
    for mut d in deals {
        assert!(d.plan.get(MARK).is_none(), "{}", d.id);
        d.qty = Decimal::ZERO;
        let e = estimate(&d, Err("нет цены".into()));
        assert_eq!(e.amount, d.proceeds - d.invested - d.spent, "{}", d.id);
        assert!(
            e.priced && e.note.starts_with("монет в сделке нет"),
            "{}",
            d.id
        );
        let mut old = d.clone();
        old.plan[MARK] = json!({"usdc": "21", "limit": "0.99", "why": "IOC", "value": "20.5"});
        assert_eq!(estimate(&old, Err("нет цены".into())), e, "{}", d.id);
    }
}

#[tokio::test]
async fn old_circle_keys_and_rows_do_not_break_load() {
    let p = dir("circle-part1-load");
    let mut deals = old_format();
    deals[0].plan = json!({
        "settlement_cycle": {"quote_cap": "10"},
        MARK: {"usdc": "21", "limit": "0.99", "why": "IOC", "market_n": 2, "applied_n": 1},
        PARTS: {"base_dex": {"to": "mexc", "sent": "5"}}
    });
    deals[1].plan = json!({"settlement_cycle": {"market": {"cex": "mexc"}}});
    let row = format!("{}@base_dex", deals[0].id);
    {
        let db = Db::open(&p.join("t.sqlite")).unwrap();
        for d in &deals {
            persist::save_deal(&db, d).await.unwrap();
        }
        db.ledger()
            .write(move |c| {
                c.execute(
                    "INSERT INTO core_state (kind, id, body, updated_at) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params!["settlement_manual_part", row, "{\"pm\":{}}", "t"],
                )
                .map(|_| ())
            })
            .await
            .unwrap();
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
}
