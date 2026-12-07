//! Файл: core/settlement_convert_part_tests.rs
//! Что делает: проверки решения владельца 30.11.2026 — возврат выручки путём денежного круга (usdt_return_circle.rs),
//! чья конверсия USDC → USDT не прошла по нашей цене, идёт так же, как сделка круга: без повторов «не вернулись»
//! (usdt_return_retry::fail; обычная ошибка при заданных повторах — «ждёт повтора», как раньше), запись «Ручного
//! управления» части с тремя кнопками конверсии вместо «Перегнать» / «Перегнано вручную»; «Сконвертировано вручную»
//! закрывает часть «вернулись» (зачислено — уже полученное плюс ввод, ушло — USDT учёта ушедшего USDC; затраты
//! возврата — в итог), второе нажатие — отказ; «Оставить как USDC» без курса — часть снова ждёт; «Конвертировать по
//! рынку» без биржи — номер попытки записан до отправки. Прямой возврат USDT (BSC, без отметки) — прежняя запись
//! «Перегнать» / «Перегнано вручную».
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (ядро на временной базе, поручение круга), settlement_convert_part.rs,
//! settlement_convert_manual.rs, usdt_return_retry.rs, manual_usdt.rs.
use super::deal::Step;
use super::engine::lk;
use super::op_error::OpError;
use super::settlement_close_tests::{core, dec, mandate};
use super::settlement_convert_miss::Miss;
use super::settlement_convert_part::{PARTS, PREFIX, PartMiss, get, is_miss};
use super::types::{CommandSource, ManualAction as A, ManualCommand, VenueId};
use super::usdt_return_state::UsdtReturn;
use crate::settings::scope::Scope;
use rust_decimal::Decimal;

fn cmd(action: A) -> ManualCommand {
    ManualCommand {
        action,
        source: CommandSource::Ui,
        by: None,
        at: chrono::Utc::now(),
    }
}

/// Закрытая сделка с частью возврата на base_dex «не вернулись» (marked — с отметкой конверсии). Возвращает: ядро, id.
async fn closed(marked: bool) -> (super::Core, String) {
    let core = core().await;
    let p = mandate();
    let mut d = super::ledger::open(
        &core,
        &p.direction,
        serde_json::json!({}),
        Decimal::ZERO,
        Some(p.wallet.clone()),
    );
    let at = p.market.dex.clone();
    super::ledger::finish(&core, &mut d, Step::Closed, "проверка").await;
    d.usdt_return = None;
    d.usdt_return_parts.clear();
    super::usdt_return_parts::put(
        &mut d,
        UsdtReturn::NotReturned {
            amount: dec("21"),
            at: at.clone(),
            result_at_failure: None,
            why: format!("{PREFIX}: IOC не исполнился"),
        },
    );
    if marked {
        let pm = PartMiss {
            miss: Miss {
                usdc: dec("20"),
                limit: dec("0.99"),
                why: "IOC конверсии X → USDT исполнился частично".into(),
                value: None,
                market_n: 0,
                applied_n: 0,
                venue: "bingx".into(),
                symbol: "X".into(),
                quote: "USDT".into(),
            },
            market: p.market.clone(),
            path: format!("{}u", d.id),
            amount: dec("21"),
            to: p.market.cex.clone(),
            sent: dec("21.5"),
            credited: dec("1"),
            fee_usd: None,
        };
        let mut o = serde_json::Map::new();
        o.insert(at.0.clone(), serde_json::to_value(&pm).unwrap());
        d.plan[PARTS] = serde_json::Value::Object(o);
    }
    let id = d.id.clone();
    super::ledger::save(&core, &d).await;
    (core, id)
}

fn codes(core: &super::Core, id: &str) -> Vec<String> {
    core.manual_records()
        .into_iter()
        .find(|r| r.deal_id == id)
        .map(|r| r.buttons.iter().map(|b| b.code.clone()).collect())
        .unwrap_or_default()
}

fn part(core: &super::Core, id: &str) -> UsdtReturn {
    lk(&core.inner.deals)[id].usdt_return.clone().unwrap()
}

#[tokio::test]
async fn miss_is_final_while_ordinary_error_is_retried() {
    let (core, id) = closed(false).await;
    let s = &core.inner.deps.settings;
    for (name, v) in [("usdt.return_retry_s", 1), ("usdt.return_retries_max", 3)] {
        s.set(name, Scope::Global, Some(serde_json::json!(v)), "test")
            .await
            .unwrap();
    }
    let (from, to) = (VenueId("base_dex".into()), VenueId("bingx".into()));
    let ordinary = OpError::from("сеть".to_string());
    assert!(!is_miss(&ordinary));
    assert!(
        super::usdt_return_retry::fail(&core, &id, dec("21"), (&from, &to), 0, &ordinary).await
    );
    assert!(matches!(part(&core, &id), UsdtReturn::Retrying { .. }));
    let miss = OpError::from(format!("{PREFIX}: IOC не исполнился"));
    assert!(is_miss(&miss));
    assert!(!super::usdt_return_retry::fail(&core, &id, dec("21"), (&from, &to), 0, &miss).await);
    assert!(matches!(part(&core, &id), UsdtReturn::NotReturned { .. }));
}

#[tokio::test]
async fn marked_part_has_convert_buttons_and_ordinary_part_keeps_old_ones() {
    let (core, id) = closed(true).await;
    assert_eq!(codes(&core, &id), ["conv_man", "keep_usdc", "conv_mkt"]);
    let rec = core
        .manual_records()
        .into_iter()
        .find(|r| r.deal_id == id)
        .unwrap();
    assert!(rec.matches(&A::KeepUsdc {
        deal_id: id.clone()
    }));
    let (bsc, bid) = closed(false).await;
    assert_eq!(codes(&bsc, &bid), ["usdt_retry", "usdt_manual"]);
}

#[tokio::test]
async fn converted_manually_closes_part_as_returned_once() {
    let (core, id) = closed(true).await;
    let press = || {
        cmd(A::ConvertedManually {
            deal_id: id.clone(),
            usdt: "19.8".into(),
        })
    };
    core.command(press()).await.unwrap();
    match part(&core, &id) {
        UsdtReturn::Done { credited, sent, .. } => {
            assert_eq!((credited, sent), (dec("20.8"), Some(dec("21.5"))))
        }
        other => panic!("ожидалась часть «вернулись»: {other:?}"),
    }
    let at = VenueId("base_dex".into());
    assert!(get(&lk(&core.inner.deals)[&id], &at).is_none());
    assert!(core.command(press()).await.is_err());
}

#[tokio::test]
async fn keep_without_rate_and_market_without_venue_keep_part_waiting() {
    let (core, id) = closed(true).await;
    assert!(
        core.command(cmd(A::KeepUsdc {
            deal_id: id.clone()
        }))
        .await
        .is_err()
    );
    assert!(matches!(part(&core, &id), UsdtReturn::NotReturned { .. }));
    let press = || {
        cmd(A::ConvertMarket {
            deal_id: id.clone(),
        })
    };
    assert!(core.command(press()).await.is_err());
    assert!(matches!(part(&core, &id), UsdtReturn::NotReturned { .. }));
    let at = VenueId("base_dex".into());
    let pm = get(&lk(&core.inner.deals)[&id], &at).unwrap();
    assert_eq!((pm.miss.market_n, pm.miss.applied_n), (1, 0));
    // Повтор — тот же ключ «<путь>m1», новый номер не берётся.
    assert!(core.command(press()).await.is_err());
    let pm = get(&lk(&core.inner.deals)[&id], &at).unwrap();
    assert_eq!((pm.miss.market_n, pm.miss.applied_n), (1, 0));
}

#[tokio::test]
async fn part_checkpoint_survives_stale_sibling_save_and_restart() {
    use super::settlement_part_checkpoint::{Row, save};
    let (core, id) = closed(true).await;
    let at = VenueId("base_dex".into());
    let stale = lk(&core.inner.deals)[&id].clone();
    let mut pm = get(&stale, &at).unwrap();
    let back = stale.usdt_return.as_ref().unwrap().clone();
    pm.miss.market_n = 1;
    let before = Row {
        deal: id.clone(),
        at: at.clone(),
        pm: pm.clone(),
        state: back.clone(),
    };
    save(&core, &before).await.unwrap();
    pm.miss.applied_n = 1;
    pm.miss.usdc = dec("10");
    pm.credited = dec("11");
    save(
        &core,
        &Row {
            deal: id.clone(),
            at: at.clone(),
            pm: pm.clone(),
            state: back,
        },
    )
    .await
    .unwrap();
    assert!(save(&core, &before).await.is_err());
    // Соседняя площадка сохраняет устаревший клон целиком уже после подтверждения IOC.
    let mut sibling = stale;
    let other = VenueId("other".into());
    super::usdt_return_parts::put(
        &mut sibling,
        UsdtReturn::Done {
            amount: dec("5"),
            credited: dec("5"),
            from: other.clone(),
            to: pm.to.clone(),
            sent: None,
            fee_usd: None,
        },
    );
    super::persist::save_deal(&core.inner.deps.db, &sibling)
        .await
        .unwrap();
    lk(&core.inner.deals).clear();
    Box::pin(super::ledger_load::load(&core)).await;
    let restored = lk(&core.inner.deals)[&id].clone();
    let mark = get(&restored, &at).unwrap();
    assert_eq!(
        (mark.miss.applied_n, mark.miss.usdc, mark.credited),
        (1, dec("10"), dec("11"))
    );
    assert!(
        super::usdt_return_parts::get(&restored, Some(&other))
            .unwrap()
            .finished()
    );
    let accepted = core
        .command(cmd(A::ConvertedManually {
            deal_id: id.clone(),
            usdt: "9.8".into(),
        }))
        .await
        .unwrap();
    assert!(accepted.contains("20.8"));
    super::persist::save_deal(&core.inner.deps.db, &sibling)
        .await
        .unwrap();
    Box::pin(super::ledger_load::load(&core)).await;
    assert!(matches!(part(&core,&id),UsdtReturn::Done {credited,..} if credited==dec("20.8")));
    assert!(
        core.command(cmd(A::ConvertedManually {
            deal_id: id.clone(),
            usdt: "9.8".into()
        }))
        .await
        .is_err()
    );
}

#[tokio::test]
async fn broken_manual_checkpoint_blocks_only_its_part_and_keeps_other_deals_loaded() {
    let (core, id) = Box::pin(closed(true)).await;
    let p = mandate();
    let second = super::settlement_close_tests::open(&core, &p);
    super::persist::save_deal(&core.inner.deps.db, &second)
        .await
        .unwrap();
    let bad = format!("{id}@base_dex");
    core.inner.deps.db.ledger().write(move|c|c.execute("INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_manual_part',?1,'bad JSON','test')",[bad]).map(|_|())).await.unwrap();
    lk(&core.inner.deals).clear();
    Box::pin(super::ledger_load::load(&core)).await;
    assert!(lk(&core.inner.deals).contains_key(&second.id));
    let d = lk(&core.inner.deals)[&id].clone();
    assert!(
        matches!(d.usdt_return.as_ref(),Some(UsdtReturn::NotReturned{why,..}) if why.contains("Повреждена запись"))
    );
    let why = core
        .command(cmd(A::ConvertMarket {
            deal_id: id.clone(),
        }))
        .await
        .unwrap_err();
    assert!(format!("{why:?}").contains("Повреждена запись"));
    let relay = Box::pin(super::usdt_return_attempt::attempt(
        &core,
        &id,
        dec("21"),
        (&p.market.dex, &p.market.cex),
        "retry",
    ))
    .await;
    assert!(matches!(relay,Err(e) if e.message.contains("Повреждена запись")));
}
