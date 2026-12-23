//! Файл: tests/exit_tax_609.rs
//! Что делает: решение 609 — налог продажи по событиям пробы отличает скрытый налог от движения цены. Налог — на записи
//! узла tests/data/exit_tax_609/sales.json: SMARS (отражение, в Transfer — сумма уже после налога) и продажи без налога
//! через исполнители v5–v7 (Uniswap V4, Infinity CL). Решение ядра — на настоящем ядре и SQLite во временной папке:
//! SMARS закрывается, монета без налога при движении цены 5 % — нет, без замера налога — как в 248; снятие отметок.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::venues::bsc_dex::exec::exit_tax, tests/buy_bound_common. Моков нет.

mod buy_bound_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use arb::core::Core;
use arb::core::deps::Deps;
use arb::core::types::{Asset, CheckState, CoinCheck, ExitGap, ExitTax, TokenTaxes, VenueId};
use arb::core::{blacklist, exit_gap, exit_gap_open};
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::{scope::Scope, store::Store};
use arb::storage::{db::Db, journal::Journal};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::executor::abi::ArbExecutor;
use arb::venues::bsc_dex::exec::{exit_gap::model_tax, exit_tax};
use buy_bound_common::{d, read};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Пара V2 SMARS/WBNB (docs/notes/reflection-facts-2026-11-10.md, раздел 1) — из события Swap записи.
fn pair(sale: &CallResult, router: Address) -> Address {
    let mine = Some(router.into_word());
    let mut swaps = sale.logs.iter().filter(|l| l.topics.get(1).copied() == mine);
    swaps.find(|l| l.data.len() == 128).unwrap().address
}

fn at(v: &Value, k: &str) -> Address {
    v[k].as_str().unwrap().parse().unwrap()
}

/// Налог записи: пулы исполнителя — из шагов самого вызова, берущих монету.
fn tax(row: &Value) -> Decimal {
    let sale: CallResult = serde_json::from_value(row["answer"][0].clone()).unwrap();
    let who = (at(row, "wallet"), at(row, "caller"));
    let sold: U256 = row["sold"].as_str().unwrap().parse().unwrap();
    let coin = at(row, "coin");
    let input: alloy_primitives::Bytes = row["calls"][0]["input"].as_str().unwrap().parse().unwrap();
    let pools = match ArbExecutor::executeCall::abi_decode(&input) {
        Ok(c) => c.steps.iter().filter(|s| s.tokenIn == coin).map(|s| s.pool).collect(),
        Err(_) => vec![pair(&sale, who.1)],
    };
    assert_eq!(exit_tax::pct(&sale.logs, coin, who, sold, &[]), None, "пулов нет");
    let other = [Address::repeat_byte(7)];
    assert_eq!(exit_tax::pct(&sale.logs, coin, who, sold, &other), None, "вход не прочитан");
    exit_tax::pct(&sale.logs, coin, who, sold, &pools).unwrap()
}

#[test]
fn the_tax_is_read_from_the_events_of_the_same_probe() {
    let v = read("exit_tax_609/sales.json");
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 7);
    for r in rows {
        let (name, t) = (r["case"].as_str().unwrap(), tax(r));
        if name.starts_with("SMARS") {
            // Продано 12.4267·10^18 единиц, пара увидела 11.3299 (в Transfer — 11.1841, после налога 10 %).
            assert_eq!(t.round_dp(4), d("8.8265"));
        } else {
            assert_eq!(t, Decimal::ZERO, "{name}");
        }
    }
    // Доли с разным налогом складываются по входу: 100 монет без налога и 100 с налогом 10 % — 5 %.
    let two = model_tax(&[(d("100"), d("0")), (d("90"), d("10"))]).unwrap();
    assert_eq!(two.round_dp(6), d("5"));
    assert_eq!(model_tax(&[(d("1"), d("100"))]), None);
}

async fn start(name: &str) -> (Core, Store, Journal) {
    let dir = std::env::temp_dir().join(format!("arb-exit-609-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let vault = arb::secrets::Vault::locked(dir.join("secrets.enc"));
    let (s, j) = (settings.clone(), journal.clone());
    let notifier = Notifier { http: reqwest::Client::new(), settings, vault, journal };
    let (settings, journal) = (s.clone(), j.clone());
    let gw = Registry::new();
    let deps = Deps { gw, settings, journal, notifier, db, changes, buffer: 64, data_dir: dir };
    let core = Core::start(deps).await;
    s.set("guard.exit_gap_pct", Scope::Global, Some(json!("0.5")), "тест").await.unwrap();
    (core, s, j)
}

fn coin(n: u8) -> Asset {
    Asset { ticker: format!("C{n}"), chain: None, contract: Some(Address::repeat_byte(n)) }
}

/// Замер продажи: модель, получено, модельный налог, измеренный налог.
fn gap(a: &Asset, model: Decimal, real: Decimal, t: Decimal, seen: Option<Decimal>) -> ExitGap {
    ExitGap {
        venue: VenueId("bsc_dex".into()),
        asset: a.clone(),
        deal_id: "д609".into(),
        model_usdt: model,
        real_usdt: real,
        model_tax_pct: t,
        tax: seen.map(|real_pct| ExitTax { model_pct: t, real_pct }),
    }
}

fn check(a: &Asset, sell_pct: Decimal) -> CoinCheck {
    let z = Decimal::ZERO;
    let taxes = CheckState::Known(TokenTaxes { buy_pct: z, sell_pct, transfer_pct: z });
    let (venue, asset) = (VenueId("bsc_dex".into()), a.clone());
    CoinCheck { venue, asset, taxes, source: "тест".into(), checked_at: None, wait: None }
}

#[tokio::test]
async fn only_a_tax_above_the_model_closes_the_coin() {
    let (core, s, j) = start("close").await;
    let note = |a: &Asset| blacklist::manual(&s, a, &[]).map(|n| n.unwrap());
    let v = read("exit_tax_609/sales.json");
    let row = &v["rows"][0];
    // SMARS: модельный налог бота 10.11 — 7.6687 %, выход модели — ответ пары на полную сумму при нём.
    let (t, real) = (d("7.6687"), d(row["received"].as_str().unwrap()));
    let got: U256 = row["answer"][0]["logs"][2]["data"].as_str().unwrap().parse().unwrap();
    let full = d(row["untaxed_wbnb"].as_str().unwrap()) / d(&got.to_string());
    let model = real * full * (d("100") - t) / d("100");
    let smars = coin(1);
    exit_gap::on_gap(&core, gap(&smars, model, real, t, Some(tax(row)))).await;
    let text = note(&smars).expect("настоящий налог — закрыта");
    assert!(text.starts_with("Авто (решение 609)") && text.contains("измерен 8.826"), "{text}");
    // Прежний налог проверки её не открывает и заметку не меняет; налог, сошедшийся с измеренным, — открывает.
    exit_gap_open::on_check(&core, &check(&smars, t)).await;
    assert_eq!(note(&smars).as_deref(), Some(text.as_str()));
    exit_gap_open::on_check(&core, &check(&smars, d("8.83"))).await;
    assert_eq!(note(&smars), None);
    // Налога нет, цена ушла на 5 % — не закрыта, числа в журнале.
    let plain = coin(2);
    exit_gap::on_gap(&core, gap(&plain, d("100"), d("95"), Decimal::ZERO, Some(Decimal::ZERO))).await;
    assert_eq!(note(&plain), None);
    j.flushed().await;
    let log = j.list(100, None).await.unwrap();
    let moved = "движение цены: модель 100 ";
    assert!(log.iter().any(|e| e.kind == "core.exit_gap" && e.message.contains(moved)));
}

/// Налог не измерен — как в 248, с пометкой; закрытую по 248 проверка с прежним налогом не открывает — пишет в заметку.
#[tokio::test]
async fn an_unmeasured_tax_keeps_decision_248() {
    let (core, s, _j) = start("old").await;
    let note = |a: &Asset| blacklist::manual(&s, a, &[]).map(|n| n.unwrap());
    let a = coin(3);
    exit_gap::on_gap(&core, gap(&a, d("100"), d("95"), Decimal::ZERO, None)).await;
    let first = note(&a).unwrap();
    assert!(first.starts_with("Авто (решение 248)") && first.contains("налог не измерен"), "{first}");
    for (t, shown) in [("0", "налог сейчас 0% — проверьте"), ("1.23", "налог сейчас 1.2% — проверьте")] {
        exit_gap_open::on_check(&core, &check(&a, d(t))).await;
        let now = note(&a).expect("сама не открывается");
        assert!(now.starts_with(&first) && now.ends_with(shown), "{now}");
        assert_eq!(exit_gap_open::hint(&now, d(t)), None, "та же заметка не переписывается");
    }
    exit_gap_open::on_check(&core, &check(&a, d("5"))).await;
    assert_eq!(note(&a), None, "налог сошёлся с замером — снята, как раньше");
}
