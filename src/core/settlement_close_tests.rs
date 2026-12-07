//! Файл: core/settlement_close_tests.rs
//! Что делает: проверки закрытия сделки денежного круга Base (аудит 28.11.2026, п. 1–2):
//! остатки нормального исполнения (покупка на DEX и обратное направление) не держат сделку — итог проходит;
//! остаток монеты меньше шага пары — пыль (как BSC); частичный IOC — круг закрыт, остаток — позиция застрявшей монеты; отказ до первого денежного шага
//! закрывает сделку без денег и снимает бронь quote_cap; есть запись шага, повторы не заданы — остановка с причиной
//! (settlement_stuck.rs).
//! Кто вызывает: cargo test.
//! От чего зависит: test_core.rs (ядро на временной базе, пустой реестр площадок), settlement_close.rs,
//! settlement_untouched.rs, settlement_rest.rs, settlement_run.rs (follow).
use super::deal::{Deal, Step};
use super::engine::{lk, wr};
use super::settlement_close::{Residuals, settle};
use super::settlement_cycle::{FIELD, Mandate};
use super::settlement_market::Market;
use super::settlement_state::Leg;
use super::types::{Asset, ChainId, DexAccountId, Direction, VenueId};
use rust_decimal::Decimal;
use std::str::FromStr;

pub(super) async fn core() -> super::Core {
    let dir = std::env::temp_dir().join(format!(
        "arb-settle-close-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    super::test_core::open(&dir).await
}

pub(super) fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn asset() -> Asset {
    Asset {
        chain: None,
        contract: None,
        ticker: "X".into(),
    }
}

/// Сделка после продажи: монеты на площадке продажи, выручка подтверждена.
pub(super) fn sold(buy: &str, sell: &str, qty: &str) -> Deal {
    let d = Direction {
        asset: asset(),
        buy_on: VenueId(buy.into()),
        sell_on: VenueId(sell.into()),
    };
    let mut deal = Deal::new("t-close".into(), d, serde_json::json!({}), Decimal::ZERO);
    deal.at = VenueId(sell.into());
    deal.qty = dec(qty);
    deal.invested = dec("100");
    deal.proceeds = dec("101");
    deal
}

/// Правила пары биржи: шаг 1, без минимумов (справочник SpotPairs).
pub(super) fn pair(core: &super::Core, venue: &str) {
    let p: crate::gateway::events::SpotPairState = serde_json::from_value(serde_json::json!({
        "ticker": "X", "status": 1, "online": true, "api_buy": true, "api_sell": true,
        "step_size": "1", "min_notional": null, "max_notional": null, "min_qty": null, "max_qty": null
    }))
    .unwrap();
    wr(&core.inner.market)
        .pairs
        .entry(VenueId(venue.into()))
        .or_default()
        .insert("X".into(), p);
}

#[tokio::test]
async fn buy_on_dex_remainders_close() {
    let core = core().await;
    // Покупка на DEX по средней цене: USDC в кошельке, остаток конверсии на бирже, монета продана целиком.
    let mut d = sold("base_dex", "bingx", "0");
    let r = Residuals {
        target_sender: Decimal::ZERO,
        cash_sender: dec("0.37"),
        cash_receiver: dec("1.25"),
    };
    settle(&core, &mut d, &r, dec("2"), dec("10"))
        .await
        .unwrap();
    assert!(
        d.timeline
            .iter()
            .any(|(_, t)| t.contains("остаются балансами счетов"))
    );
}

#[tokio::test]
async fn reverse_direction_remainders_close() {
    let core = core().await;
    // Покупка на бирже: монета после округления вывода на бирже, USDC сверх вывода в кошельке, USDC после конверсии.
    let mut d = sold("bingx", "base_dex", "0");
    let r = Residuals {
        target_sender: dec("0.004"),
        cash_sender: dec("0.02"),
        cash_receiver: dec("0.6"),
    };
    settle(&core, &mut d, &r, dec("2"), dec("10"))
        .await
        .unwrap();
}

#[tokio::test]
async fn coin_below_step_is_dust() {
    let core = core().await;
    pair(&core, "bingx");
    let mut d = sold("base_dex", "bingx", "0.3");
    let r = Residuals {
        target_sender: Decimal::ZERO,
        cash_sender: Decimal::ZERO,
        cash_receiver: dec("0.5"),
    };
    settle(&core, &mut d, &r, dec("2"), dec("10"))
        .await
        .unwrap();
    assert_eq!(d.qty, Decimal::ZERO);
    assert_eq!(d.dust, dec("0.3"));
}

#[tokio::test]
async fn partial_ioc_closes_cycle_and_leaves_stuck_position() {
    let core = core().await;
    pair(&core, "bingx");
    let zero = Residuals {
        target_sender: Decimal::ZERO,
        cash_sender: Decimal::ZERO,
        cash_receiver: Decimal::ZERO,
    };
    // Куплено 10, продажа круга (IOC) исполнилась на 7: на бирже остаток 3 при шаге 1 — продаваемый.
    let mut d = sold("base_dex", "bingx", "3");
    d.spent = dec("2");
    d.plan =
        serde_json::json!({FIELD: {"quote_cap": "25"}, "settlement_residuals": {}, "qty": "10"});
    settle(&core, &mut d, &zero, dec("2"), dec("10"))
        .await
        .unwrap();
    assert_eq!(d.qty, Decimal::ZERO);
    assert_eq!(d.invested, dec("70"));
    assert_eq!(d.spent, dec("1.4"));
    assert!(
        d.timeline
            .iter()
            .any(|(_, t)| t.starts_with("остаток 3 передан в продажу застрявшей монеты"))
    );
    let child_id = format!("{}s", d.id);
    let c = lk(&core.inner.deals).get(&child_id).cloned().unwrap();
    assert_eq!(c.step, Step::Selling);
    assert_eq!(
        (c.qty, c.invested, c.spent),
        (dec("3"), dec("30"), dec("0.6"))
    );
    assert_eq!(c.at, VenueId("bingx".into()));
    assert!(c.plan.get(FIELD).is_none() && c.plan.get("settlement_residuals").is_none());
    assert_eq!(c.plan[super::settlement_rest::OF], serde_json::json!(d.id));
    // Повтор прохода (после перезапуска) позицию не дублирует и долю статей затрат не снимает второй раз.
    let mut again = sold("base_dex", "bingx", "3");
    again.spent = dec("2");
    again.plan = d.plan.clone();
    settle(&core, &mut again, &zero, dec("2"), dec("10"))
        .await
        .unwrap();
    assert_eq!(
        lk(&core.inner.deals)
            .values()
            .filter(|x| x.id.starts_with(&d.id))
            .count(),
        1
    );
    assert_eq!(again.invested, dec("70"));
    // Сделка круга закрыта (итог — 101 − 70 − 1.4): бронь quote_cap снята, в деньгах монеты — только вложенное
    // открытой позиции застрявшей монеты, как у BSC (invested − proceeds).
    // Закрытие круга в рабочем коде — только ledger::finish (сторож tests/core_close_guard.rs); здесь проверяется
    // только деньги монеты после него, поэтому сделка круга просто убирается из открытых.
    lk(&core.inner.deals).remove(&d.id);
    assert_eq!(d.proceeds - d.invested - d.spent, dec("29.6"));
    let stuck = lk(&core.inner.deals).get(&child_id).cloned().unwrap();
    assert!(stuck.is_open());
    assert_eq!(exposure(&core), dec("30"));
}

#[tokio::test]
async fn missing_proceeds_stay() {
    let core = core().await;
    let zero = Residuals {
        target_sender: Decimal::ZERO,
        cash_sender: Decimal::ZERO,
        cash_receiver: Decimal::ZERO,
    };
    let mut d = sold("base_dex", "bingx", "0");
    d.proceeds = Decimal::ZERO;
    assert!(
        settle(&core, &mut d, &zero, dec("2"), dec("10"))
            .await
            .is_err()
    );
}

pub(super) fn mandate() -> Mandate {
    let market = Market {
        dex: VenueId("base_dex".into()),
        chain: ChainId("base".into()),
        evm_chain_id: 8453,
        cex_network: "BASE".into(),
        cex: VenueId("bingx".into()),
        asset: asset(),
        cex_asset_symbol: None,
        quote: "USDT".into(),
    };
    Mandate {
        target_cex: "X".into(),
        target_dex: "X".into(),
        accounts: serde_json::from_value(serde_json::json!({"wallet": "w1", "cex": "bingx"}))
            .unwrap(),
        direction: Direction {
            asset: asset(),
            buy_on: market.cex.clone(),
            sell_on: market.dex.clone(),
        },
        market,
        wallet: DexAccountId("w1".into()),
        qty: dec("10"),
        buy_limit: dec("2"),
        sell_limit: dec("2.1"),
        quote_cap: dec("25"),
        leg: Leg::Return {
            available_amount: dec("21"),
            minimum_price: dec("0.99"),
        },
    }
}

/// Открытая сделка круга (как settlement_run::begin до follow). Возвращает: сделку.
pub(super) fn open(core: &super::Core, p: &Mandate) -> Deal {
    let mut plan = serde_json::json!({});
    plan[FIELD] = serde_json::to_value(p).unwrap();
    let deal = super::ledger::open(
        core,
        &p.direction,
        plan,
        Decimal::ZERO,
        Some(p.wallet.clone()),
    );
    super::ledger::recompute_exposure(core);
    deal
}

fn exposure(core: &super::Core) -> Decimal {
    lk(&core.inner.exposure)
        .per_coin
        .get(&asset())
        .copied()
        .unwrap_or_default()
}

pub(super) async fn step_row(core: &super::Core, id: String) {
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            c.execute(
                "INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_action',?1,'{}','t')",
                [id],
            )
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn untouched_reads_step_keys() {
    let core = core().await;
    let id = "20261128X";
    assert!(
        super::settlement_untouched::untouched(&core, id)
            .await
            .unwrap()
    );
    // Чужая сделка с тем же началом id не считается.
    step_row(&core, format!("[\"withdraw\",\"{id}1\",\"bingx\"]")).await;
    assert!(
        super::settlement_untouched::untouched(&core, id)
            .await
            .unwrap()
    );
    // Часть шага (разрешение) — уже движение денег (газ).
    step_row(
        &core,
        format!("[\"target-order\",\"{id}\",\"w1\"]/approve/a/set"),
    )
    .await;
    assert!(
        !super::settlement_untouched::untouched(&core, id)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn cash_hold_counts_as_moved() {
    let core = core().await;
    let id = "20261128Y".to_string();
    let deal = id.clone();
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            c.execute(
                "INSERT INTO cex_funds(action,bucket,client,deal,funding,cap) VALUES ('a','[\"bingx\",\"k\",\"USDT\"]','c',?1,1,'1')",
                [deal],
            )
        })
        .await
        .unwrap();
    assert!(
        !super::settlement_untouched::untouched(&core, &id)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn refusal_before_funding_closes_without_money() {
    let core = core().await;
    let p = mandate();
    let deal = open(&core, &p);
    let id = deal.id.clone();
    assert_eq!(exposure(&core), dec("25"));
    // Площадок в реестре нет — отказ на первой проверке прохода, ни одного денежного шага.
    super::settlement_run::follow(&core, deal, &p)
        .await
        .unwrap();
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(d.step, Step::Closed);
    assert_eq!(d.result_usd, Some(Decimal::ZERO));
    assert!(d.buy.is_none() && d.invested.is_zero());
    assert_eq!(exposure(&core), Decimal::ZERO);
}

/// Живые GPS/KOR/MOEW 29.11.2026: раньше сделка с денежным шагом после отказа оставалась открытой молча. Теперь
/// повторы не заданы (исчерпаны) — остановка с причиной: «Ручное управление» (остановленные) и Telegram, исполнитель
/// круга её больше не ведёт (settlement_stuck.rs).
#[tokio::test]
async fn refusal_after_money_step_halts_for_human() {
    let core = core().await;
    let p = mandate();
    let deal = open(&core, &p);
    let id = deal.id.clone();
    step_row(
        &core,
        format!("[\"target-order\",\"{id}\",\"w1\",\"bingx\"]"),
    )
    .await;
    let _ = super::settlement_run::follow(&core, deal, &p).await;
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(d.step, Step::Halted);
    assert!(
        d.timeline
            .iter()
            .any(|(_, t)| t.contains("денежный круг не продвигается"))
    );
}
