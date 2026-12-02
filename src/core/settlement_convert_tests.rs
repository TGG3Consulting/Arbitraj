//! Файл: core/settlement_convert_tests.rs
//! Что делает: проверки решения владельца 30.11.2026 (T-SETTLE-IOC): обратная конверсия круга USDC → USDT не прошла по
//! нашей цене — сделка сразу в «Ручное управление» (без повторов) с тремя кнопками и без кнопок продажи монеты;
//! частичный IOC — USDT за исполненную часть в сделке, в запись — только остаток (решение арбитра, вопрос 6); остаток
//! округления до шага — пыль, как раньше; «Сконвертировано вручную» закрывает сделку суммой, предел ввода — как у
//! «Продано вручную» (вопрос 7); «Оставить как USDC» без курса учёта — отказ, сделка ждёт; «Конвертировать по рынку»
//! без исполнения — номер попытки сохранён до POST, повтор нажатия продолжает тот же ключ (двойной конверсии нет).
//! Обычная остановленная сделка (BSC, без отметки) — прежняя запись с прежними кнопками.
//! Итог IOC — в форме разбора окончательного ответа ордера адаптером (venues/mexc/order_state.rs result по GET
//! /api/v3/order: executedQty 0 → NotFilled, avg 0, без комиссий; cumulativeQuoteQty → gross_quote).
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (ядро на временной базе, поручение круга, открытие сделки),
//! settlement_convert_miss.rs, settlement_convert_manual.rs, settlement_convert_check.rs, settlement_cash.rs, manual_feed.rs.
use super::deal::Step;
use super::engine::{lk, wr};
use super::settlement_cash::{PRICE_MISS, cash, price_miss};
use super::settlement_close_tests::{core, dec, mandate, open};
use super::settlement_convert_miss::{MARK, Miss, marked, returned};
use super::settlement_market::Market;
use super::settlement_state::{Leg, Path};
use super::settlement_transfer::Movement;
use super::types::{
    CommandSource, ManualAction as A, ManualCommand, Side, TradeRequest, TradeResult, TradeStatus,
    Transfer, TransferStatus,
};
use crate::gateway::settlement_intent::SpotFill;
use rust_decimal::Decimal;

/// Правила пары расчётного актива на бирже круга (тикер «X» поручения mandate): шаг 1, без минимумов.
fn pair(core: &super::Core) {
    let p: crate::gateway::events::SpotPairState = serde_json::from_value(serde_json::json!({
        "ticker": "X", "status": 1, "online": true, "api_buy": true, "api_sell": true,
        "step_size": "1", "min_notional": null, "max_notional": null, "min_qty": null, "max_qty": null
    }))
    .unwrap();
    wr(&core.inner.market)
        .pairs
        .entry(super::types::VenueId("bingx".into()))
        .or_default()
        .insert("X".into(), p);
}

/// Итог IOC продажи расчётного актива так, как его отдаёт адаптер: исполнено filled за gross (без комиссий).
fn ioc(m: &Market, qty: &str, filled: &str, gross: &str) -> SpotFill {
    let filled = dec(filled);
    SpotFill {
        trade: TradeResult {
            request: TradeRequest {
                venue: m.cex.clone(),
                asset: m.asset.clone(),
                side: Side::Sell,
                qty: dec(qty),
                worst_price: dec("0.99"),
                deal_id: "t".into(),
                route: None,
                exit_position: true,
                remeasure: None,
            },
            status: if filled.is_zero() {
                TradeStatus::NotFilled
            } else {
                TradeStatus::PartiallyFilled
            },
            filled_qty: filled,
            avg_price: if filled.is_zero() {
                Decimal::ZERO
            } else {
                dec(gross) / filled
            },
            fees: vec![],
            venue_ref: "C02__ioc".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        },
        gross_quote: dec(gross),
    }
}

/// Зачисление расчётного актива на биржу круга (перевод пути возврата). Ошибок нет.
fn moved(m: &Market, amount: &str) -> Movement {
    let t = |venue: &super::types::VenueId| Transfer {
        venue: venue.clone(),
        asset: m.asset.clone(),
        network: "BASE".into(),
        amount: dec(amount),
        status: TransferStatus::Credited,
        venue_ref: "r".into(),
        tx_hash: Some("0x01".into()),
        fee: None,
        updated_at: chrono::Utc::now(),
    };
    Movement {
        debited: None,
        sent: t(&m.dex),
        credit: t(&m.cex),
    }
}

fn path(m: &Market, id: &str, credited: &str, fill: Option<SpotFill>) -> Path {
    let p = mandate();
    Path {
        accounts: None,
        market: Some(m.clone()),
        plan: p.plan(
            id,
            Leg::Return {
                available_amount: dec(credited),
                minimum_price: dec("0.99"),
            },
        ),
        conversion: fill.map(|f| cash(m, &f, dec(credited)).unwrap()),
        movement: Some(moved(m, credited)),
        to_trading: None,
    }
}

#[tokio::test]
async fn zero_fill_ioc_goes_to_manual_with_all_usdc() {
    let core = core().await;
    pair(&core);
    let m = mandate().market;
    let p = path(&m, "t1", "21", Some(ioc(&m, "21", "0", "0")));
    let plan = p.plan.clone();
    let b = returned(&core, &m, &plan, Ok(p), dec("0.99"), false)
        .await
        .unwrap();
    assert_eq!((b.credited, b.held), (Decimal::ZERO, dec("21")));
    let miss = b
        .miss
        .expect("IOC без исполнения — запись «конверсия не прошла»");
    assert_eq!(miss.usdc, dec("21"));
    assert!(miss.why.contains("не исполнился"));
}

#[tokio::test]
async fn partial_fill_keeps_usdt_and_sends_only_rest() {
    let core = core().await;
    pair(&core);
    let m = mandate().market;
    let p = path(&m, "t2", "21", Some(ioc(&m, "21", "15", "14.85")));
    let plan = p.plan.clone();
    let b = returned(&core, &m, &plan, Ok(p), dec("0.99"), false)
        .await
        .unwrap();
    assert_eq!(b.credited, dec("14.85"));
    assert_eq!(b.miss.expect("остаток 6 — не пыль").usdc, dec("6"));
}

#[tokio::test]
async fn rounding_rest_below_step_is_dust_as_before() {
    let core = core().await;
    pair(&core);
    let m = mandate().market;
    // Исполнено всё, что помещается в шаг 1: остаток 0.4 — пыль, сделка закрывается как раньше.
    let mut p = path(&m, "t3", "21.4", None);
    p.conversion = Some(cash(&m, &ioc(&m, "21", "21", "20.79"), dec("21.4")).unwrap());
    let plan = p.plan.clone();
    let b = returned(&core, &m, &plan, Ok(p), dec("0.99"), false)
        .await
        .unwrap();
    assert!(b.miss.is_none());
    assert_eq!((b.credited, b.held), (dec("20.79"), dec("0.4")));
}

#[tokio::test]
async fn price_worse_than_limit_before_order_goes_to_manual() {
    let core = core().await;
    let m = mandate().market;
    let p = path(&m, "t4", "21", None);
    super::settlement_recovery::save(&core.inner.deps.db, &p, None)
        .await
        .unwrap();
    let e = format!("{PRICE_MISS}: лимит 0.99, по стакану на 21 X — до 0.98");
    assert!(price_miss(&e) && !price_miss("Недостаточно глубины спотовой конверсии"));
    let b = returned(&core, &m, &p.plan, Err(e), dec("0.99"), false)
        .await
        .unwrap();
    assert_eq!((b.credited, b.held), (Decimal::ZERO, dec("21")));
    assert!(b.miss.unwrap().why.contains("ордер не ставился"));
    // Прочий отказ пути — как раньше (повторы и ожидание у исполнителя).
    let other = returned(&core, &m, &p.plan, Err("сеть".into()), dec("0.99"), false).await;
    assert_eq!(other.err().as_deref(), Some("сеть"));
}

fn miss(usdc: &str) -> Miss {
    Miss {
        usdc: dec(usdc),
        limit: dec("0.99"),
        why: "IOC конверсии X → USDT не исполнился".into(),
        value: None,
        market_n: 0,
        applied_n: 0,
        venue: "bingx".into(),
        symbol: "X".into(),
        quote: "USDT".into(),
    }
}

fn cmd(action: A) -> ManualCommand {
    ManualCommand {
        action,
        source: CommandSource::Ui,
        by: None,
        at: chrono::Utc::now(),
    }
}

/// Сделка круга с отметкой «конверсия не прошла» после остановки исполнителем. Возвращает: ядро и id сделки.
async fn halted() -> (super::Core, String) {
    let core = core().await;
    let p = mandate();
    let mut deal = open(&core, &p);
    deal.invested = dec("20");
    deal.proceeds = dec("1");
    deal.plan[MARK] = serde_json::to_value(miss("21")).unwrap();
    let id = deal.id.clone();
    // Площадок в реестре нет — проход отказывает; отметка есть — остановка сразу, без повторов.
    super::settlement_run::follow(&core, deal, &p)
        .await
        .unwrap();
    (core, id)
}

#[tokio::test]
async fn marked_deal_halts_at_once_with_three_buttons_and_no_sales() {
    let (core, id) = halted().await;
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(d.step, Step::Halted);
    assert!(d.timeline.iter().any(|(_, t)| t.contains("без повторов")));
    let rec = core
        .manual_records()
        .into_iter()
        .find(|r| r.deal_id == id)
        .expect("запись «Ручного управления»");
    let codes: Vec<&str> = rec.buttons.iter().map(|b| b.code.as_str()).collect();
    assert_eq!(codes, ["conv_man", "keep_usdc", "conv_mkt"]);
    assert!(rec.buttons[0].input.is_some());
    assert!(rec.matches(&A::ConvertMarket {
        deal_id: id.clone()
    }));
}

#[tokio::test]
async fn converted_manually_closes_with_input_once() {
    let (core, id) = halted().await;
    let press = |usdt: &str| {
        cmd(A::ConvertedManually {
            deal_id: id.clone(),
            usdt: usdt.into(),
        })
    };
    assert!(core.command(press("-1")).await.is_err());
    assert_eq!(lk(&core.inner.deals)[&id].step, Step::Halted);
    core.command(press("20.5")).await.unwrap();
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(d.step, Step::Closed);
    assert_eq!(d.proceeds, dec("21.5"));
    // Второе нажатие — отказ: сделка уже закрыта.
    assert!(core.command(press("20.5")).await.is_err());
}

#[test]
fn manual_input_limit_is_the_sold_manually_rule() {
    let s = ("21".parse().unwrap(), "X", "USDT");
    assert!(super::settlement_convert_check::within(dec("21"), dec("5"), dec("22"), s).is_ok());
    assert!(super::settlement_convert_check::within(dec("21"), dec("5"), dec("22.1"), s).is_err());
}

#[tokio::test]
async fn keep_without_ledger_rate_waits() {
    let (core, id) = halted().await;
    let r = core
        .command(cmd(A::KeepUsdc {
            deal_id: id.clone(),
        }))
        .await;
    assert!(r.is_err());
    assert_eq!(lk(&core.inner.deals)[&id].step, Step::Halted);
}

#[tokio::test]
async fn market_attempt_number_is_kept_for_the_same_order() {
    let (core, id) = halted().await;
    let press = || {
        cmd(A::ConvertMarket {
            deal_id: id.clone(),
        })
    };
    // Биржи в реестре нет — конверсия не состоялась; номер попытки записан до отправки.
    assert!(core.command(press()).await.is_err());
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(d.step, Step::Halted);
    let m = marked(&d).unwrap();
    assert_eq!((m.market_n, m.applied_n), (1, 0));
    // Повтор продолжает тот же ключ «<сделка>m1» — новый номер не берётся, пока итог не учтён.
    assert!(core.command(press()).await.is_err());
    let m = marked(&lk(&core.inner.deals)[&id]).unwrap();
    assert_eq!((m.market_n, m.applied_n), (1, 0));
}

#[tokio::test]
async fn ordinary_halted_deal_keeps_its_buttons() {
    let core = core().await;
    let p = mandate();
    let mut deal = open(&core, &p);
    deal.qty = dec("3");
    super::ledger::finish(&core, &mut deal, Step::Halted, "проверка").await;
    let rec = core
        .manual_records()
        .into_iter()
        .find(|r| r.deal_id == deal.id)
        .unwrap();
    let codes: Vec<&str> = rec.buttons.iter().map(|b| b.code.as_str()).collect();
    assert_eq!(codes, ["sell_now", "sell_ret", "sold_man"]);
}

#[tokio::test]
async fn imo_credited_but_free_shortage_retries_then_offers_manual_control() {
    let core = core().await;
    let p: Path = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/20261202105429188IMO.json"
    ))
    .unwrap();
    let journal: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/balance.json"
    ))
    .unwrap();
    let message = journal["message"].as_str().unwrap();
    let required = dec(message
        .split("требуется ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap());
    let free = dec(message.split("свободно ").nth(1).unwrap());
    let budget = p.movement.as_ref().unwrap().credit.amount;
    let m = p.market.as_ref().unwrap();
    let limit = match &p.plan.leg {
        Leg::Return { minimum_price, .. } => *minimum_price,
        _ => unreachable!(),
    };
    super::settlement_recovery::save(&core.inner.deps.db, &p, None)
        .await
        .unwrap();
    let e = super::settlement_cash::require_free(
        &m.cex.0,
        m.cex_symbol(),
        required,
        budget,
        free,
        Some(Decimal::ZERO),
    )
    .unwrap_err();
    assert!(
        returned(&core, m, &p.plan, Err(e.clone()), limit, false)
            .await
            .is_err()
    );
    let mark = returned(&core, m, &p.plan, Err(e), limit, true)
        .await
        .unwrap()
        .miss
        .unwrap();
    assert_eq!(mark.usdc, budget);
    assert!(mark.why.contains("0.007506000000000107") && mark.why.contains("ордер не ставился"));
    assert!(
        returned(
            &core,
            m,
            &p.plan,
            Err("Неизвестный исход IOC".into()),
            limit,
            true
        )
        .await
        .is_err()
    );
    assert!(
        super::settlement_cash::require_free(
            &m.cex.0,
            m.cex_symbol(),
            required,
            budget,
            budget,
            Some(Decimal::ZERO)
        )
        .is_ok()
    );
}

#[tokio::test]
async fn imo_alternative_close_requires_durable_ioc_to_be_applied() {
    use super::settlement_convert_manual::{What, guard_alternative};
    use crate::gateway::{pending::PendingRef, settlement_intent as intent};
    let core = core().await;
    let p: Path = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/20261202102438058IMO.json"
    ))
    .unwrap();
    let m = p.market.as_ref().unwrap();
    let mut miss = miss("139.613798");
    miss.market_n = 1;
    let base = p.plan.deal.as_str();
    let db = &core.inner.deps.db;
    let mut fill = ioc(m, "139.61", "100", "100.12");
    let id = format!("{base}m1");
    fill.trade.request.deal_id = id.clone();
    let key = serde_json::to_string(&("order", &id, &m.cex, Side::Sell, m)).unwrap();
    let lookup = PendingRef::order("USDCUSDT", &id, fill.trade.request.qty);
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .is_ok()
    );
    intent::scope(
        db,
        &key,
        intent::Request::Order(Box::new(fill.trade.request.clone())),
        intent::before_send(&lookup),
    )
    .await
    .unwrap();
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .is_err()
    );
    let old = intent::load(db, &key).await.unwrap().unwrap();
    intent::confirm(db, &key, &old, intent::Outcome::Order(Box::new(fill)))
        .await
        .unwrap();
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Manual("100".into()))
            .await
            .is_err()
    );
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Market)
            .await
            .is_ok()
    );
    miss.applied_n = 1;
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .is_ok()
    );
}
