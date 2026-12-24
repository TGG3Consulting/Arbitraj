//! Файл: tests/exit_late_609.rs
//! Что делает: решение 609. 1) Комиссия вывода пришла после продажи или до неё (core/exit_gap_late.rs): PIG 09.11 (решение
//! 247; комиссия условная — в данных сделки её нет) закрыта при допуске 0.5 и 0.9, при 1.5 — нет; факт чужой сделки,
//! другой площадки или монеты не считается; закрытой монете заметку не меняет. 2) М12 у исполнителя: проба целиком на
//! записях узла (tests/data/exit_min_607, exit_tax_609) — нативная монета в перепроверку налогов не ставится.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::venues::bsc_dex::exec, tests/{exit_replay_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, U256};
use arb::core::types::{Asset, Cost, CostKind, ExitGap, ExitTax, VenueId};
use arb::core::{blacklist, exit_gap, exit_gap_late as late};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::remeasure;
use arb::venues::bsc_dex::num::to_decimal;
use axum::{Json, Router, routing::post};
use buy_bound_common::{d, read};
use exit_core_common::{sale, start};
use exit_replay_common::net;
use rust_decimal::Decimal;
use serde_json::{Value, json};

fn pig(n: u8) -> Asset {
    Asset { chain: None, ticker: "PIG".into(), contract: Some(Address::repeat_byte(n)) }
}

/// Налог перевода PIG: отправлено 7453353189, зачислено 7065220091, комиссия — условная, при ней удержано ровно 5 %.
fn fact() -> Decimal {
    let (sent, got) = (d("7453353189"), d("7065220091"));
    let fee = |kind, coin: &str| Cost::new(kind, d("16279408"), coin, false);
    let tax = |f: Option<&Cost>| late::credit_tax(sent, f, "PIG", got);
    assert_eq!(tax(None), None, "комиссия не пришла");
    assert_eq!(tax(Some(&fee(CostKind::WithdrawFee, "USDT"))), None, "не в монете");
    assert_eq!(tax(Some(&fee(CostKind::TransferGas, "PIG"))), None, "газ — не комиссия вывода");
    let pct = tax(Some(&fee(CostKind::WithdrawFee, "PIG"))).unwrap();
    assert_eq!(pct.round_dp(4), d("5"));
    pct
}

/// Замер продажи PIG: модель 4.0003 %, проба 4.5002 %, граница — при всей недостаче 5.2074 % (комиссия неизвестна).
fn gap(deal: &str, a: &Asset) -> ExitGap {
    ExitGap {
        venue: VenueId("bsc_dex".into()),
        asset: a.clone(),
        deal_id: deal.into(),
        model_usdt: d("102.101336"),
        real_usdt: d("100.8175"),
        model_tax_pct: d("4.0003"),
        tax: Some(ExitTax { model_pct: d("4.0003"), real_pct: d("4.5002"), by_credit: false }),
    }
}

#[tokio::test]
async fn the_late_fee_of_the_same_deal_closes_the_coin() {
    let (core, s, _j) = start("late").await;
    let note = |a: &Asset| blacklist::manual(&s, a, &[]).map(|n| n.unwrap());
    let (dex, other) = (VenueId("bsc_dex".into()), VenueId("base_dex".into()));
    let mut n = 0;
    for (max, closed) in [("0.9", true), ("1.5", false)] {
        s.set("guard.exit_gap_pct", Scope::Global, Some(json!(max)), "тест").await.unwrap();
        for sale_first in [true, false] {
            n += 1;
            let (a, deal) = (pig(n), format!("pig-609-{n}"));
            if sale_first {
                exit_gap::on_gap(&core, gap(&deal, &a)).await;
                assert_eq!(note(&a), None, "без факта — движение цены");
                late::on_fact(&core, "чужая сделка", &dex, &a, fact()).await;
                assert_eq!(note(&a), None, "факт чужой сделки");
            }
            late::on_fact(&core, &deal, &dex, &a, fact()).await;
            assert_eq!(note(&a).is_some(), closed && sale_first, "{max}: факт без продажи не закрывает");
            if !sale_first {
                exit_gap::on_gap(&core, gap(&deal, &a)).await;
            }
            assert_eq!(note(&a).is_some(), closed, "{max}, продажа раньше факта: {sale_first}");
            let first = note(&a);
            if let Some(text) = &first {
                assert!(text.starts_with("Авто (решение 609)") && text.contains("по зачислению 5%"), "{text}");
            }
            late::on_fact(&core, &deal, &dex, &a, d("6")).await;
            assert_eq!(note(&a), first, "второй заметки нет");
        }
    }
    // 0.5: закрывает уже проба (4.5002 %), поздний факт заметку не меняет.
    s.set("guard.exit_gap_pct", Scope::Global, Some(json!("0.5")), "тест").await.unwrap();
    let a = pig(50);
    exit_gap::on_gap(&core, gap("pig-609-50", &a)).await;
    let first = note(&a).expect("закрыта");
    late::on_fact(&core, "pig-609-50", &dex, &a, fact()).await;
    assert_eq!(note(&a), Some(first));
    // Допуск не задан — закрытия нет; факт другой площадки или монеты — тоже.
    s.set("guard.exit_gap_pct", Scope::Global, None, "тест").await.unwrap();
    exit_gap::on_gap(&core, gap("pig-609-51", &pig(51))).await;
    late::on_fact(&core, "pig-609-51", &dex, &pig(51), fact()).await;
    assert_eq!(note(&pig(51)), None);
    s.set("guard.exit_gap_pct", Scope::Global, Some(json!("0.9")), "тест").await.unwrap();
    for (n, venue, coin) in [(52, &other, pig(52)), (53, &dex, pig(99))] {
        let deal = format!("pig-609-{n}");
        exit_gap::on_gap(&core, gap(&deal, &pig(n))).await;
        late::on_fact(&core, &deal, venue, &coin, fact()).await;
        assert_eq!(note(&pig(n)), None, "{deal}");
    }
}

/// Узел-петля: первая проба — записанный пустой откат v6 по минимуму, вторая (minOut 1) — записанная продажа.
async fn node(revert: Value, sale: Value) -> String {
    let asked = Arc::new(AtomicUsize::new(0));
    let answer = move |Json(b): Json<Value>| {
        let result = match b["method"].as_str().unwrap() {
            "eth_chainId" => json!("0x38"),
            "eth_simulateV1" => match asked.fetch_add(1, Ordering::SeqCst) {
                0 => json!([{ "calls": [revert] }]),
                _ => json!([{ "calls": [sale] }]),
            },
            m => panic!("запрос, которого в пробе нет: {m}"),
        };
        async move { Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result})) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(answer));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    url
}

/// М12: у исполнителя нативная монета (адрес = dex.native_wrapped) после отката и замера — ни в перепроверку, ни ядру на
/// закрытие; та же запись при другой обёртке — обычная монета, как раньше. Замер у обеих есть: его читает решение 526.
#[tokio::test]
async fn the_executor_does_not_recheck_the_native_coin() {
    let find = |file: &str, name: &str| -> Value {
        let v = read(file);
        let mut rows = v["rows"].as_array().unwrap().iter();
        rows.find(|r| r["case"].as_str().unwrap().starts_with(name)).unwrap().clone()
    };
    let revert = find("exit_min_607/revert.json", "исполнитель v6")["simulate"].clone();
    let row = find("exit_tax_609/sales.json", "исполнитель v6, вид 19");
    let got: U256 = row["received"].as_str().unwrap().parse().unwrap();
    let model = to_decimal(got, 18).unwrap() / d("0.95");
    for native in [true, false] {
        let mut n = net("bsc").await;
        let (mut call, wallet, _) = sale(&row);
        let coin = call.token_in;
        let own = Scope::Venue("bsc_dex".into());
        let url = node(revert.clone(), row["answer"][0].clone()).await;
        let wrapped = if native { coin } else { Address::repeat_byte(9) };
        for (k, v) in [("bsc.node_http_url", url), ("dex.native_wrapped", format!("{wrapped:#x}"))] {
            n.env.ctx.settings.set(k, own.clone(), Some(json!(v)), "тест").await.unwrap();
        }
        let mut r = n.req(None);
        r.asset.contract = Some(coin);
        call.min_out = got + U256::ONE;
        let (at, exp) = ((141_087_377, 1_798_057_000), [(model, Decimal::ZERO)]);
        let ctx = n.env.ctx.clone();
        let out = remeasure::probe(&ctx, &r, &mut call, wallet, at, (18, 18), "", &exp, &n.env).await;
        let e = out.unwrap_err();
        assert!(e.message.contains("пере-замер: модель"), "{}", e.message);
        assert!(e.message.contains("[проба 526:"), "{}", e.message);
        let w = n.env.wake.clone();
        for q in [&w.taxes, &w.hooks, &w.quoter, &w.pass] {
            assert_eq!(q.take().0.is_empty(), native, "{native}");
        }
        assert_eq!(n.gap().is_none(), native, "{native}");
    }
}
