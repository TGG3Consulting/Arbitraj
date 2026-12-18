//! Файл: tests/core_credit_range_525.rs
//! Что делает: решение 525 — зачисление по блокчейну по доказуемому диапазону прихода; поступления без хозяина ждут
//! хеш отправителя. Входы — числа журнала инцидента 14.12 (10SET, Bitget → DEX, четыре вывода на один кошелёк):
//! tests/data/credit_range_2026-12-14/journal.json (debit, приходы, комиссия справочника и факт, сокращённые хеши
//! журнала — полных в записи нет, не придумываем).
//! - bounds: таблица диапазонов (низ = (debit − справочник) · (1 − 1%), верх = debit);
//! - 4802.16725 — сразу засчитан 23532538; остальные три — ждут хеш (не засчитаны, не чужие);
//! - set_tx каждого — своё поступление закрывает своё ожидание, чужое не засчитано; повтор события — без изменений;
//! - блокатор (вывод без ожидания) рядом — даже 4802.16725 не засчитан;
//! - дедуп: logIndex у обоих — по индексу, иначе по количеству;
//! - перепутанные выводы (ревью Р1/Р2): пара ждёт хеш B — без тревоги; B получила хеш — сошлось или вне допуска
//!   (тревога); срок пары вышел — тревога.
//!
//! Образец — tests/core_credit_chain_418.rs. Адрес токена 10SET в записи нет — берётся записанный адрес USDT
//! (проверяется сверка по количеству и хешу, не сам токен).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::settings, arb::storage. Моков нет: площадок в реестре нет — проверяется решение
//! ядра по событию.

use alloy_primitives::Address;
use chrono::{Duration, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::core::Core;
use arb::core::credit_match::Pick;
use arb::core::credit_range::{Range, bounds, pick_range};
use arb::core::deps::Deps;
use arb::core::settlement_unit::UnitRatio;
use arb::core::types::{Asset, BalanceChange, BalanceKind, DexAccountId, VenueId};
use arb::core::{credit_cross, credit_event, credit_park, credit_watch};
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;

const USDT: &str = "0x55d398326f99059ff775485246999027b3197955";
const WALLET: &str = "bitget";

/// Запись журнала 14.12.
fn rec() -> Value {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/credit_range_2026-12-14/journal.json"
    );
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn d(v: &Value) -> Decimal {
    v.as_str().unwrap().parse().unwrap()
}

/// Вывод: (id, debit, приход, хеш).
fn rows() -> Vec<(String, Decimal, Decimal, String)> {
    rec()["withdrawals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            let s = |k: &str| w[k].as_str().unwrap().to_string();
            (s("id"), d(&w["debit"]), d(&w["arrival"]), s("hash"))
        })
        .collect()
}

/// Диапазон вывода по справочнику (налог 0, единицы 1:1 — как в записи).
fn range(debit: Decimal) -> Range {
    let r = rec();
    bounds(
        debit,
        debit - d(&r["fee_reference"]),
        Decimal::ZERO,
        &UnitRatio::IDENTITY,
        d(&r["tolerance_pct"]),
    )
    .unwrap()
}

#[test]
fn bounds_and_pick_on_journal_numbers() {
    let all = rows();
    let ranges: Vec<Range> = all.iter().map(|w| range(w.1)).collect();
    let fact = d(&rec()["fee_fact"]);
    for (w, r) in all.iter().zip(&ranges) {
        assert!(r.contains(w.2), "свой приход {} в своём диапазоне", w.0);
        assert!(
            (w.1 - fact - w.2).abs() < Decimal::new(1, 5),
            "приход = debit − факт. комиссия"
        );
    }
    let by = |id: &str| all.iter().position(|w| w.0 == id).unwrap();
    let big = by("23532538");
    assert_eq!(
        pick_range(&ranges, all[big].2),
        Pick::One(big),
        "4802.17 — однозначно 23532538"
    );
    for w in all.iter().filter(|w| w.0 != "23532538") {
        assert!(
            matches!(pick_range(&ranges, w.2), Pick::Many(n) if n >= 3),
            "{} — ждёт хеш",
            w.0
        );
    }
    let mut with_unknown = ranges.clone();
    with_unknown.push(Range::Unknown);
    assert_eq!(
        pick_range(&with_unknown, all[big].2),
        Pick::Many(2),
        "блокатор «может всё»"
    );
}

/// Ядро на базе во временной папке; допуск 1%, события и блокчейн — да, срок хеша 1200 с (как карантин 14.12).
async fn start(name: &str) -> Core {
    start_with(name, 1200).await.0
}

/// То же с заданным сроком хеша (transfer.max_time_s); возвращает и журнал.
async fn start_with(name: &str, max_time_s: u64) -> (Core, Journal) {
    let dir = std::env::temp_dir().join(format!("arb-range525-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        journal: journal.clone(),
    };
    let core = Core::start(Deps {
        gw: Registry::new(),
        settings: settings.clone(),
        journal: journal.clone(),
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: dir.to_path_buf(),
    })
    .await;
    let v = Scope::Venue("bsc_dex".into());
    let tol = rec()["tolerance_pct"].clone();
    for (n, value) in [
        ("transfer.credit_amount_tolerance_pct", tol),
        ("transfer.credit_by_event", json!(true)),
        ("transfer.credit_by_chain", json!(true)),
        ("transfer.max_time_s", json!(max_time_s)),
    ] {
        settings
            .set(n, v.clone(), Some(value), "тест")
            .await
            .unwrap();
    }
    (core, journal)
}

fn asset() -> Asset {
    Asset {
        ticker: "USDT".into(),
        chain: None,
        contract: Some(USDT.parse::<Address>().unwrap()),
    }
}

fn deposit(hash: &str, delta: Decimal, log_index: Option<u64>) -> BalanceChange {
    BalanceChange {
        log_index,
        venue: VenueId("bsc_dex".into()),
        asset: asset(),
        delta,
        kind: BalanceKind::Deposit,
        own: false,
        tx_hash: Some(hash.to_string()),
        at: Utc::now(),
        source: "журнал 14.12".into(),
        account: Some(DexAccountId(WALLET.into())),
    }
}

/// Ожидание вывода Bitget → DEX: приход по справочнику, диапазон, кошелёк, «вооружено» секунду назад.
fn ticket(core: &Core, id: &str, debit: Decimal) -> credit_watch::Ticket {
    let t = credit_watch::register(
        core,
        id,
        &VenueId("bitget".into()),
        &VenueId("bsc_dex".into()),
        &asset(),
        debit - d(&rec()["fee_reference"]),
    );
    t.set_account(Some(DexAccountId(WALLET.into())));
    t.set_chain(Utc::now() - Duration::seconds(1));
    t.set_range(range(debit));
    t
}

#[tokio::test]
async fn series_14_12_each_gets_its_own() {
    let core = start("series").await;
    let all = rows();
    let tickets: Vec<_> = all.iter().map(|w| ticket(&core, &w.0, w.1)).collect();
    for w in &all {
        credit_event::on_change(&core, deposit(&w.3, w.2, None)).await;
    }
    for (w, t) in all.iter().zip(&tickets) {
        if w.0 == "23532538" {
            assert_eq!(t.chain_hit().expect("однозначно — сразу").delta, w.2);
        } else {
            assert!(
                t.chain_hit().is_none() && t.closing().is_none(),
                "{} ждёт хеш",
                w.0
            );
        }
    }
    // Повтор события — без изменений.
    credit_event::on_change(&core, deposit(&all[0].3, all[0].2, None)).await;
    for (w, t) in all.iter().zip(&tickets).filter(|(w, _)| w.0 != "23532538") {
        assert!(t.set_tx(&w.3).is_empty(), "чужие ждут, не внешние");
        let c = t.closing().expect("своё по хешу");
        assert_eq!(
            (c.delta, c.tx_hash.as_deref()),
            (w.2, Some(w.3.as_str())),
            "{} — своё",
            w.0
        );
    }
}

#[tokio::test]
async fn blocker_nearby_blocks_even_unique() {
    let core = start("blocker").await;
    let all = rows();
    let w = all.iter().find(|w| w.0 == "23532538").unwrap();
    let t = ticket(&core, &w.0, w.1);
    let block = credit_park::block(
        &core,
        &VenueId("bsc_dex".into()),
        &asset(),
        Some(DexAccountId(WALLET.into())),
    );
    credit_event::on_change(&core, deposit(&w.3, w.2, None)).await;
    assert!(
        t.chain_hit().is_none(),
        "вывод без ожидания рядом — ждём хеш"
    );
    drop(block);
    t.set_tx(&w.3);
    assert_eq!(t.closing().expect("по хешу").delta, w.2);
}

#[test]
fn dedup_key_log_index_only_when_both() {
    let w = &rows()[0];
    let a = deposit(&w.3, w.2, Some(7));
    assert!(credit_park::same_event(&a, &deposit(&w.3, w.2, Some(7))));
    assert!(
        !credit_park::same_event(&a, &deposit(&w.3, w.2, Some(8))),
        "два лога одной транзакции"
    );
    assert!(
        credit_park::same_event(&a, &deposit(&w.3, w.2, None)),
        "индекс у одного — по количеству"
    );
    assert!(!credit_park::same_event(
        &a,
        &deposit(&w.3, rows()[1].2, None)
    ));
}

/// Строки журнала core.transfer_chain уровня Error.
async fn errors(j: &Journal) -> Vec<String> {
    j.flushed().await;
    j.list(1000, None)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.kind == "core.transfer_chain" && e.level == arb::storage::journal::Level::Error
        })
        .map(|e| e.message)
        .collect()
}

/// Пара журнала 14.12: A = 23522044 (свой приход 4506.51320, хеш 0xbd50) засчитана приходом B = 23538067 (4518.71099,
/// хеш 0x81d0). Ожидание B — без блокчейна (точка), с ожидаемым приходом `want`. Свой приход A уже пришёл.
async fn pair(core: &Core, want: Decimal) -> (credit_watch::Ticket, (String, String), Decimal) {
    let all = rows();
    let a = all.iter().find(|w| w.0 == "23522044").unwrap().clone();
    let b = all.iter().find(|w| w.0 == "23538067").unwrap().clone();
    let t = credit_watch::register(
        core,
        &b.0,
        &VenueId("bitget".into()),
        &VenueId("bsc_dex".into()),
        &asset(),
        want,
    );
    t.set_account(Some(DexAccountId(WALLET.into())));
    credit_event::on_change(core, deposit(&a.3, a.2, None)).await;
    (t, (a.3, b.3), a.2)
}

/// Сверка хеша A: биржа отдала хеш A, засчитан приход B.
async fn record(core: &Core, hash_b: &str, hash_a: &str) -> Option<credit_cross::Verdict> {
    let coin = arb::core::coin_key::scope_id(&asset());
    let to = VenueId("bsc_dex".into());
    credit_cross::record(core, "23522044", &to, &coin, hash_b, hash_a).await
}

#[tokio::test]
async fn cross_waits_then_settles_on_fact_numbers() {
    let (core, j) = start_with("cross-ok", 1200).await;
    let want = rows().iter().find(|w| w.0 == "23538067").unwrap().2;
    let (t, (ha, hb), got_a) = pair(&core, want).await;
    let v = record(&core, &hb, &ha).await;
    assert_eq!(
        v,
        Some(credit_cross::Verdict::Waiting),
        "хеша B ещё нет — ждём"
    );
    assert!(
        errors(&j).await.is_empty(),
        "Р1: пока пара ждёт — тревоги нет"
    );
    t.set_tx(&hb);
    let c = t.closing().expect("B закрыта приходом A");
    assert_eq!(
        c.delta,
        got_a.min(want),
        "B берёт min(приход A, ожидание B)"
    );
    assert!(credit_cross::settled(&core, "23538067"));
    assert!(credit_cross::settled(&core, "23522044"));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(errors(&j).await.is_empty(), "сошлось — без тревоги");
}

#[tokio::test]
async fn cross_out_of_tolerance_alarms_on_reference_numbers() {
    let (core, j) = start_with("cross-tol", 1200).await;
    let r = rec();
    let b = rows().into_iter().find(|w| w.0 == "23538067").unwrap();
    // Ожидание по справочнику (как 14.12): приход A отличается на 4,3% — больше допуска 1%.
    let (t, (ha, hb), _) = pair(&core, b.1 - d(&r["fee_reference"])).await;
    let v = record(&core, &hb, &ha).await;
    assert_eq!(v, Some(credit_cross::Verdict::Waiting));
    t.set_tx(&hb);
    assert!(
        t.closing().is_none(),
        "вне допуска — B приходом A не закрыта"
    );
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let e = errors(&j).await;
    assert!(
        e.iter()
            .any(|m| m.contains("не подходит к ожиданию сделки 23538067"))
    );
}

#[tokio::test]
async fn cross_expired_alarms() {
    let (core, j) = start_with("cross-exp", 1).await;
    let want = rows().iter().find(|w| w.0 == "23538067").unwrap().2;
    let (_t, (ha, hb), _) = pair(&core, want).await;
    let v = record(&core, &hb, &ha).await;
    assert_eq!(v, Some(credit_cross::Verdict::Waiting));
    assert!(errors(&j).await.is_empty());
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let e = errors(&j).await;
    assert!(
        e.iter().any(|m| m.contains("не получила хеш")),
        "Р2: срок пары — тревога"
    );
}
