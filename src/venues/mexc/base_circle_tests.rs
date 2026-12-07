//! Файл: venues/mexc/base_circle_tests.rs
//! Что делает: сквозной прогон ноги Return круга Base (биржа → base_dex) живой сделки MOEW 20261129181558589MOEW на
//! живых записях MEXC (tests/data/base_circle_2026-11-29, tests/data/mexc_2026-11-29) — через разбор адаптера
//! (transfers.rs transfer_of / withdraw_state, deposits.rs deposit_state, history_norm.rs) и сверку ядра
//! (core/settlement_transfer.rs verified). Каждый шаг проверяется отдельно, сообщение говорит, где оборвалось бы:
//! шаг 1 — создание вывода MOEW, ответ {"id"}; шаг 2 — история вывода MOEW: статусы 3 и 5 — ждём, 7 — отправлен с
//! хешем, сеть и тикер заявки; шаг 3 — сверка перевода монеты с зачислением в кошелёк Base (запись base_dex из
//! сделки); шаг 4 — вывод USDC из кошелька: адрес депозита MEXC USDC/BASE совпадает с адресом записи депозита; шаг 5 —
//! депозит USDC: статусы 4 и 9 — ждём, 5 — зачислен; шаг 6 — сверка денежной ноги на записи «USDC-BASE».
//!
//! Не на живых записях (их нет за 28–29.11): продажа на DEX и IOC USDC → USDT (ордера), перевод на торговый счёт
//! (MEXC зачисляет на спот, логика ядра — settlement_to_trading_tests.rs), нога Fund (вывода USDC с MEXC в записях нет).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/data, transfers.rs, deposits.rs, history_norm.rs, networks_parse.rs, core/settlement_transfer.
use super::history_norm;
use crate::core::types::{Asset, ChainId, Transfer, TransferStatus, VenueId};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::Value;

const MOEW_TX: &str = "0x81ea2ca007b2c02f606f4c7e5ec4e35bdae8c884f231963226c10fa3c99d0a96";
const USDC_TX: &str = "0x2f679edfc4cb41263707700e337867b55bcc8acbefae84227cad9db131551161";

fn rows(json: &str) -> Vec<Value> {
    let all: Vec<Value> = serde_json::from_str(json).unwrap();
    all.iter()
        .flat_map(|e| e["m"].as_array().cloned().unwrap_or_default())
        .collect()
}

fn base(ticker: &str, contract: &str) -> Asset {
    Asset {
        chain: Some(ChainId("base".into())),
        ticker: ticker.into(),
        contract: contract.parse().ok(),
    }
}

fn mexc_coin(ticker: &str) -> Asset {
    Asset {
        chain: None,
        ticker: ticker.into(),
        contract: None,
    }
}

fn names() -> (history_norm::Names, super::history_coin::HistoryCoins) {
    let data: Value = serde_json::from_str(include_str!(
        "../../../tests/data/mexc_2026-11-21/config_getall.json"
    ))
    .unwrap();
    let p = super::networks_parse::parse_networks(
        &data,
        "BSC",
        &VenueId("mexc".into()),
        true,
        &Default::default(),
    )
    .unwrap();
    (p.names, p.history)
}

#[test]
fn moew_return_leg_on_live_mexc_records() {
    let (names, history) = names();
    let mexc = VenueId("mexc".into());
    let dex = VenueId("base_dex".into());
    // 1) Создание вывода: ответ POST /api/v3/capital/withdraw — id вывода.
    let created: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/data/base_circle_2026-11-29/mexc_capital_withdraw_moew.json"
    ))
    .unwrap();
    let body: Value = serde_json::from_str(created[0]["m"].as_str().unwrap()).unwrap();
    let id = super::num::text_opt(&body, "id").expect("шаг 1: ответ создания вывода без id");
    // 2) История вывода MOEW по этому id: 3, 5 — ждём; 7 — отправлен.
    let history_rows = rows(include_str!(
        "../../../tests/data/base_circle_2026-11-29/mexc_withdraw_history_moew.json"
    ));
    let request = Transfer {
        venue: mexc.clone(),
        asset: mexc_coin("MOEW"),
        network: "BASE".into(),
        amount: "774245.54".parse().unwrap(),
        status: TransferStatus::Pending,
        venue_ref: id.clone(),
        tx_hash: None,
        fee: None,
        updated_at: Utc::now(),
    };
    let mut sent = None;
    for r in &history_rows {
        let code = r["status"].as_i64().unwrap();
        let st = super::transfers::withdraw_state(code)
            .unwrap_or_else(|c| panic!("шаг 2: статус вывода {c} — отказ/неизвестный"));
        let mut t = super::transfers::transfer_of(mexc.clone(), r, &id, st).unwrap();
        history_norm::withdrawal(&names, Some(&history), &request, &mut t);
        assert_eq!(
            (t.asset.ticker.as_str(), t.network.as_str()),
            ("MOEW", "BASE"),
            "шаг 2: вид заявки"
        );
        match code {
            3 | 5 => assert_eq!(
                t.status,
                TransferStatus::Pending,
                "шаг 2: статус {code} — ждём"
            ),
            7 => sent = Some(t),
            other => panic!("шаг 2: неожиданный статус {other}"),
        }
    }
    let sent = sent.expect("шаг 2: нет записи «отправлен» (7)");
    assert_eq!(sent.tx_hash.as_deref(), Some(MOEW_TX), "шаг 2: хеш вывода");
    // 3) Зачисление в кошелёк Base — запись base_dex из сделки (GET /api/deals): сеть «base», venue_ref «хеш#индекс лога».
    let moew = base("MOEW", "0x15ac90165f8b45a80534228bdcb124a011f62fee");
    let credit = Transfer {
        venue: dex.clone(),
        asset: moew.clone(),
        network: "base".into(),
        amount: "774145.54".parse().unwrap(),
        status: TransferStatus::Credited,
        venue_ref: format!("{MOEW_TX}#100"),
        tx_hash: Some(MOEW_TX.into()),
        fee: None,
        updated_at: Utc::now(),
    };
    let debited = request.amount;
    let leg = crate::core::settlement_transfer::verified(
        (&mexc_coin("MOEW"), &moew),
        sent,
        credit,
        (&mexc, &dex),
        ("BASE", "base"),
        (debited, debited),
    );
    assert!(
        leg.is_ok(),
        "шаг 3: сверка перевода монеты: {:?}",
        leg.err()
    );
    // 4) Вывод USDC из кошелька на MEXC — адрес депозита USDC/BASE и адрес записи депозита совпадают.
    let addr: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/data/base_circle_2026-11-29/mexc_deposit_address_usdc_base.json"
    ))
    .unwrap();
    let book: Value = serde_json::from_str(addr[0]["m"].as_str().unwrap()).unwrap();
    let address = book[0]["address"].as_str().unwrap();
    assert_eq!(book[0]["netWork"], "BASE", "шаг 4: сеть адреса депозита");
    // 5) Депозит USDC: 4 и 9 — ждём; 5 — зачислен.
    for r in rows(include_str!(
        "../../../tests/data/base_circle_2026-11-29/mexc_deposit_hisrec_usdc_base_pending.json"
    )) {
        let code = r["status"].as_i64().unwrap();
        assert_eq!(
            r["address"].as_str(),
            Some(address),
            "шаг 5: депозит не на адрес MEXC"
        );
        let st = super::deposits::deposit_state(code).unwrap();
        assert_eq!(
            st,
            TransferStatus::Sent,
            "шаг 5: статус {code} — ещё не зачислено, ждём"
        );
    }
    let done: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/data/mexc_2026-11-29/deposit_hisrec_usdc_base.json"
    ))
    .unwrap();
    let st = super::deposits::deposit_state(done[0]["status"].as_i64().unwrap()).unwrap();
    assert_eq!(st, TransferStatus::Credited, "шаг 5: статус 5 — зачислен");
    // 6) Сверка денежной ноги на живой записи «USDC-BASE».
    let mut deposit = super::transfers::transfer_of(mexc.clone(), &done[0], USDC_TX, st).unwrap();
    history_norm::deposit(&names, Some(&history), &mexc_coin("USDC"), &mut deposit);
    let usdc = base("USDC", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913");
    let amount: Decimal = "107.373892".parse().unwrap();
    let wallet_sent = Transfer {
        venue: dex.clone(),
        asset: usdc.clone(),
        network: "base".into(),
        amount,
        status: TransferStatus::Sent,
        venue_ref: USDC_TX.into(),
        tx_hash: Some(USDC_TX.into()),
        fee: None,
        updated_at: Utc::now(),
    };
    let cash = crate::core::settlement_transfer::verified(
        (&usdc, &usdc),
        wallet_sent,
        deposit,
        (&dex, &mexc),
        ("base", "BASE"),
        (amount, amount),
    );
    assert!(
        cash.is_ok(),
        "шаг 6: сверка денежной ноги: {:?}",
        cash.err()
    );
}
