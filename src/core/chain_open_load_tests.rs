//! Тесты chain_open_load.rs (решение 618, К12) на записанной сделке DOS 04.12.2026 (tests/data/restart_filled_2026-12-04/
//! deal_DOS.json — вывод mexc → bsc_dex засчитан по блокчейну): какие выводы возвращаются в реестр и до какого срока.
//! Время вывода и срок задаёт тест.

use super::super::chain_open::on;
use super::*;
use crate::core::engine::wr;
use crate::gateway::contract::VenueKind;
use crate::settings::value::Scope;
use serde_json::json;

fn dos() -> Deal {
    let raw =
        std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut x: serde_json::Value = serde_json::from_str(&raw).unwrap();
    // Сумм прибыли в записи нет (как restart_filled_tests.rs).
    x["plan_profit_usd"] = json!("0");
    serde_json::from_value(x).unwrap()
}

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

#[test]
fn only_chain_credited_withdrawals_from_exchanges() {
    let d = dos();
    let dex = |x: &VenueId| x.0 == "bsc_dex";
    let got = of(&d, dex);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].sent.venue_ref, d.transfers[0].venue_ref);
    assert_eq!(
        (&got[0].sent.venue, &got[0].to),
        (&v("mexc"), &v("bsc_dex"))
    );
    // Вывод закрыла сама биржа (строки зачисления по блокчейну нет) — возвращать нечего.
    let mut plain = d.clone();
    plain.timeline.retain(|(_, t)| !t.contains("по блокчейну"));
    assert!(of(&plain, dex).is_empty());
    // Получатель не DEX или отправитель не биржа — нет.
    assert!(of(&d, |_| false).is_empty() && of(&d, |_| true).is_empty());
}

#[tokio::test]
async fn restart_returns_young_entries_until_deadline() {
    let path = std::env::temp_dir().join(format!("arb-open-618-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    // Своя биржа теста: реестр один на процесс.
    let cex = v("mexc-618");
    *wr(&core.inner.kinds) = vec![
        (cex.clone(), VenueKind::Cex),
        (v("bsc_dex"), VenueKind::Dex),
    ];
    let mut d = dos();
    d.transfers[0].venue = cex.clone();
    let (sent, got) = (&d.transfers[0], &d.transfers[1]);
    let tx = sent.tx_hash.as_deref().unwrap();
    let note = crate::core::credit_chain::note(&cex, got.amount, &got.asset.ticker, tx);
    d.note(note);
    d.transfers[0].updated_at = Utc::now() - chrono::Duration::seconds(60);
    let coin = crate::core::coin_account::key(&cex, &d.transfers[1].asset);
    lk(&core.inner.deals).insert(d.id.clone(), d.clone());
    assert_eq!(restore(&core).await, 0, "срок не задан");
    let set = |s: u64| {
        let store = core.inner.deps.settings.clone();
        async move {
            let n = "transfer.max_time_s";
            store
                .set(n, Scope::Global, Some(json!(s)), "тест")
                .await
                .unwrap();
        }
    };
    set(30).await;
    assert_eq!(restore(&core).await, 0, "срок вышел до перезапуска");
    assert!(on(&cex, &coin, None).is_empty());
    // У получателя срок длинный, у биржи — короче: запись живёт по меньшему, и возврат на биржу, который ждёт её срок
    // от своего начала (не раньше вывода), из-за записи не срывается.
    set(3600).await;
    let store = core.inner.deps.settings.clone();
    let limit = 65;
    let own = Scope::Venue(cex.0.clone());
    store
        .set("transfer.max_time_s", own, Some(json!(limit)), "тест")
        .await
        .unwrap();
    let begin = Utc::now();
    assert_eq!(restore(&core).await, 1);
    let seen = on(&cex, &coin, None);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].until <= begin + chrono::Duration::seconds(limit));
    assert_eq!((&seen[0].deal, seen[0].qty), (&d.id, d.transfers[0].amount));
    let id = d.transfers[0].venue_ref.as_str();
    assert!(on(&cex, &coin, Some(id)).is_empty(), "свой вывод не мешает");
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(on(&cex, &coin, None).is_empty(), "срок вышел — записи нет");
}
