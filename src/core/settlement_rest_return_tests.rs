//! Файл: core/settlement_rest_return_tests.rs
//! Что делает: позиция остатка круга Base (settlement_rest.rs, ключ OF) после закрытия получает возврат выручки на
//! биржу покупки, как BSC (Тигран 07.12.2026, уточнение решения 493; живой случай SOSO/GLMR 07.12 — выручка SOSOs
//! осталась в кошельке Base, GLMRs — на Bybit). Сделка самого круга возврата не получает (деньги круга на своих счетах).
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (фикстуры core, sold, pair), settlement_close.rs (settle),
//! ledger.rs (finish — общий шаг возврата, страж tests/core_close_guard.rs), usdt_return_parts.rs (get). Моков нет: ядро на временной базе, пустой реестр.
use super::deal::Step;
use super::engine::lk;
use super::settlement_close::{Residuals, settle};
use super::settlement_close_tests::{core, dec, pair, sold};
use super::settlement_cycle::FIELD;
use super::types::VenueId;
use crate::settings::scope::Scope;
use rust_decimal::Decimal;

#[tokio::test]
async fn rest_position_returns_proceeds_like_bsc() {
    let core = core().await;
    pair(&core, "bingx");
    core.inner
        .deps
        .settings
        .set(
            "usdt_return.mode",
            Scope::Global,
            Some(serde_json::json!("per_trade")),
            "test",
        )
        .await
        .unwrap();
    let zero = Residuals {
        target_sender: Decimal::ZERO,
        cash_sender: Decimal::ZERO,
        cash_receiver: Decimal::ZERO,
    };
    // Куплено 10 на base_dex, продажа круга на bingx исполнилась на 7 — остаток 3 выделен в позицию id+«s».
    let mut d = sold("base_dex", "bingx", "3");
    d.plan =
        serde_json::json!({FIELD: {"quote_cap": "25"}, "settlement_residuals": {}, "qty": "10"});
    settle(&core, &mut d, &zero, dec("2"), dec("10"))
        .await
        .unwrap();
    // Сделка круга — возврата нет, как раньше.
    super::ledger::finish(&core, &mut d, Step::Closed, "тест: круг закрыт").await;
    assert!(d.usdt_return.is_none());
    let id = format!("{}s", d.id);
    let mut c = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(c.direction.buy_on, VenueId("base_dex".into()));
    // Остаток продан на bingx за 31: выручка не на бирже покупки — возврат решается (перегон или страховка, реестр
    // площадок пуст), а не пропускается.
    c.proceeds = dec("31");
    c.qty = Decimal::ZERO;
    super::ledger::finish(&core, &mut c, Step::Closed, "тест: остаток продан").await;
    assert!(super::usdt_return_parts::get(&c, Some(&VenueId("bingx".into()))).is_some());
}
