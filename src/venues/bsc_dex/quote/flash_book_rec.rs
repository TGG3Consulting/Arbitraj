//! Файл: venues/bsc_dex/quote/flash_book_rec.rs
//! Что делает: решение 579, этап 4 — тест Т9 проекта 14.1 `flash_lenders_<сеть>` (И4, И5, F9, F10): книга займа
//! (flash_book.rs first_parse и разбор второго круга — тот же код, что у сделки) на ЗАПИСАННЫХ ответах кредиторов из
//! lenders.json каждой записи живой симуляции в tests/data (records_tests.rs on_disk; ответы сняты коллектором
//! tools/flash_record/flash_sim.py на блоке пробы): у кредитора, принятого пробой, книга читается, доступно ≥ суммы
//! пробы, комиссия книги за сумму пробы = комиссии, с которой проба прошла (поле fee записи). Без моков.
//! И отбор «принят записью» (exec/flash/proven.rs, З-1 критики) — на той же записанной книге BSC: Morpho с остатком 67 USDT.
//! Кто вызывает: cargo test (модуль подключён в quote/flash_book.rs под cfg(test)); offer, wallet, version — ещё flash_busy_rec.rs.
//! От чего зависит: quote/flash_book.rs, exec/flash/{records_tests, deploy_gate, mod}.rs, serde_json.
//! Настройки: нет.

use alloy_primitives::{Address, Bytes, U256};
use serde_json::Value;

use super::super::super::ctx::Ctx;
use super::super::super::exec::flash::records_tests::{file, on_disk};
use super::super::super::exec::flash::{Kind, Lender, deploy_gate::Summary, proven};
use super::super::flash_pick;
use super::{Offer, Partial, first_parse};
use crate::settings::accounts::ROW_DEX_DEX;

/// Что делает: записанный ответ узла (JSON-RPC) → байты или текст ошибки. Ошибок нет.
fn answer(v: &Value) -> Result<Bytes, String> {
    match v["result"].as_str() {
        Some(h) => h.parse::<Bytes>().map_err(|e| e.to_string()),
        None => Err(format!("ответ узла: {}", v.get("error").unwrap_or(v))),
    }
}

/// Что делает: книга кредитора по записанным ответам — тот же порядок вызовов, что first_calls (первый круг) и второй
/// круг (Aave — balanceOf(aToken), Balancer V2 — getFlashLoanFeePercentage). Ошибки (текст): как у first_parse.
pub(super) fn offer(l: &Lender, token: Address, b: &Value) -> Result<Offer, String> {
    let first: Vec<Result<Bytes, String>> = match l.kind {
        Kind::AaveV3 => vec![answer(&b["getReserveData"]), answer(&b["FLASHLOAN_PREMIUM_TOTAL"])],
        Kind::BalancerV2 => vec![answer(&b["balanceOf_holder"]), answer(&b["getProtocolFeesCollector"])],
        Kind::BalancerV3 => vec![answer(&b["getReservesOf"])],
        Kind::UniswapV4 | Kind::MorphoBlue | Kind::PancakeInfinity => vec![answer(&b["balanceOf_holder"])],
    };
    match first_parse(l, token, &first)? {
        Partial::Done(o) => Ok(o),
        Partial::Need(_, _, finish) => {
            let second = if l.kind == Kind::AaveV3 { &b["balanceOf_holder"] } else { &b["getFlashLoanFeePercentage"] };
            finish(&answer(second)?)
        }
    }
}

/// Т9 flash_lenders_<сеть>: книга займа на записанных ответах согласна с пробой той же записи.
#[test]
fn flash_lenders_records() {
    for r in &on_disk() {
        let text = r.text.as_str();
        let s: Summary = serde_json::from_str(text).unwrap();
        let cases: Value = serde_json::from_str(text).unwrap();
        let amount: U256 = cases["amount"].as_str().unwrap().parse().unwrap();
        let books = file(&r.dir, "lenders.json");
        let token: Address = books["token"].as_str().unwrap().parse().unwrap();
        for (c, raw) in s.cases.iter().zip(cases["cases"].as_array().unwrap()) {
            if !c.accepted() {
                continue;
            }
            let b = books["books"].as_array().unwrap().iter().find(|b| b["lender"] == c.lender.as_str()).unwrap();
            let l = Lender::parse(&c.lender).unwrap();
            let o = offer(&l, token, b).unwrap_or_else(|e| panic!("{}: {}: {e}", r.dir, c.lender));
            assert!(o.available >= amount, "{}: {}: доступно {} < пробы {amount}", r.dir, c.lender, o.available);
            // М6 критики: fee записи — строка (flash_sim.py), U256 без потери точности; число — только если влезает в u64.
            let fee = match &raw["fee"] {
                Value::String(t) => t.parse::<U256>().ok(),
                v => v.as_u64().map(U256::from),
            };
            assert!(fee.is_some(), "{}: {}: fee записи не U256: {}", r.dir, c.lender, raw["fee"]);
            let fee = fee.unwrap_or_default();
            assert_eq!(o.fee.of(amount), fee, "{}: {}: комиссия книги ≠ комиссии пробы", r.dir, c.lender);
        }
    }
}

const B: &str = "0x00000000000000000000000000000000000000b1";

/// Что делает: кошелёк w1 списка «DEX ↔ DEX» площадки с заёмщиком (настоящие настройки). Ошибок нет (паника теста).
pub(super) async fn wallet(c: &Ctx) {
    let a = c.settings.accounts();
    a.add("w1", "w1", "dex_key_w1", &format!("{}:w1", c.place.id), "тест").await.unwrap();
    let row = a.row_key(ROW_DEX_DEX, c.place.id).into_owned();
    a.list_set(&row, vec!["w1".into()], "тест").await.unwrap();
    a.set_borrower(c.place.id, "w1", Some(B.into()), "тест").await.unwrap();
}

/// Что делает: сверенная версия исполнителя заёмщика w1. Ошибок нет (паника теста).
pub(super) async fn version(c: &Ctx, ver: &str) {
    let x = "0x00000000000000000000000000000000000000e1";
    let checked = (Some(x.into()), Some(ver.into()));
    c.settings.accounts().set_borrower_checked(c.place.id, "w1", B, checked, "тест").await.unwrap();
}

/// З-1: сигнал, котировка и сделка судят кредитора одинаково. Записанная книга BSC (USDT): круг занял V4 и Infinity, займ
/// 10 USDT — без отбора берётся Morpho (комиссии нет, записью не принят), с отбором — Aave. Заёмщика ещё нет — книга как
/// есть; есть — отбор и у кошелька (котировка), и у площадки (сигнал); версия без записи — не принят никто.
#[tokio::test]
async fn unproven_lender_is_out_before_the_pick() {
    use crate::settings::scope::Scope;
    let r = on_disk().into_iter().find(|r| r.dir.contains("_bsc_live_") && r.dir.ends_with("_usd")).unwrap();
    let books = file(&r.dir, "lenders.json");
    let token: Address = books["token"].as_str().unwrap().parse().unwrap();
    let rows: Vec<super::Row> = books["books"].as_array().unwrap().iter()
        .map(|b| Lender::parse(b["lender"].as_str().unwrap()).unwrap())
        .zip(books["books"].as_array().unwrap())
        .map(|(l, b)| (l, offer(&l, token, b)))
        .collect();
    let at = |k: Kind| rows.iter().find(|(l, _)| l.kind == k).unwrap().0;
    let busy = [at(Kind::UniswapV4).address, at(Kind::PancakeInfinity).address];
    let ten = U256::from(10u64) * U256::from(10u64).pow(U256::from(18u64));
    let best = |rows: &[super::Row]| flash_pick::pick(rows, ten, &busy, &[]).map(|p| p.lender.kind);

    let c = crate::venues::bsc_dex::settings_epoch::tests::ctx("flash-proven").await;
    c.settings.set("dex.evm_chain_id", Scope::Venue(c.place.id.into()), Some(serde_json::json!(56)), "тест").await.unwrap();
    let mut now = rows.clone();
    proven::mark(&c, &mut now, false);
    assert_eq!(best(&now), Ok(Kind::MorphoBlue), "заёмщика нет — как раньше");

    wallet(&c).await;
    for (ver, want) in [("v5", Some(Kind::AaveV3)), ("v4", None)] {
        version(&c, ver).await;
        for (who, ctx, live) in [("сигнал", c.clone(), false), ("котировка", c.with_account("w1"), false), ("сделка", c.with_account("w1"), true)] {
            let mut now = rows.clone();
            proven::mark(&ctx, &mut now, live);
            assert_eq!(best(&now).ok(), want, "{who}, {ver}");
            let no = proven::refused(&now);
            assert_eq!(no.len(), if ver == "v5" { 1 } else { rows.len() }, "{who}, {ver}: {no:?}");
            assert!(no.iter().any(|l| l.starts_with("morpho_blue ")), "{who}, {ver}");
        }
    }
    let mut none = rows.clone();
    proven::mark(&c.with_account("w1"), &mut none, true);
    assert!(flash_pick::pick(&none, ten, &busy, &[]).unwrap_err().contains(proven::WHY), "причина — на экране котировки");
}

