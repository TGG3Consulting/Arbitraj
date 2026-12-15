//! Recorded entry plus two attempts through the real background worker and journal.
use super::*;

#[tokio::test]
async fn buy_plan_delivers_the_frozen_deal_attempt_and_timestamps_to_sqlite() {
    let dir = std::env::temp_dir().join(format!(
        "arb-reserve-delivery-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let core = crate::core::test_core::open(&dir).await;
    let deals = include_str!("../../tests/data/sigma_windows_2026-11-16/deals_sell_on_cex.jsonl");
    let deal: serde_json::Value = serde_json::from_str(deals.lines().next().unwrap()).unwrap();
    let id = deal["id"].as_str().unwrap();
    assert_eq!(id, "20261116202625416USDC");
    let plan = &deal["план"];
    let decimal = |v: &serde_json::Value| v.as_str().unwrap().parse::<Decimal>().unwrap();
    let direction: Direction = serde_json::from_value(deal["direction"].clone()).unwrap();
    let plan_at: DateTime<Utc> = serde_json::from_value(plan["plan_at"].clone()).unwrap();
    let snapshot_at = plan_at - chrono::Duration::milliseconds(1);
    let input = Arc::new(Input::freeze(
        Volatility::default(),
        &core.inner.deps.settings,
        &direction,
        snapshot_at,
        decimal(&plan["sigma"]),
        decimal(&plan["transit_s"]),
        Decimal::ONE,
    ));
    let observation = Pending {
        input,
        pricing: Some(Pricing {
            closure_share: None,
            proceeds: decimal(&plan["proceeds"]),
            buy_avg: decimal(&plan["invested"]) / decimal(&plan["qty"]),
            sell_avg: decimal(&plan["sell_avg"]),
            reserve_usdt: decimal(&plan["PriceMoveReserve"][0]["usdt"]),
            profit: decimal(&plan["profit_usd"]),
            exchange_rate: Some(Decimal::ONE),
        }),
    };
    let expected = serde_json::to_value(observation.calculate()).unwrap();
    // Saturating only the diagnostics permits makes a synchronous enqueue return
    // immediately. No timing threshold: this test task releases the permits afterwards.
    let full = DEAL_QUEUE.acquire_many(64).await.unwrap();
    observation.enqueue(&core, plan_at, id, 1);
    drop(full);
    observation.enqueue(&core, plan_at, id, 2);
    let evidence = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let rows = core.inner.deps.journal.list(100, None).await.unwrap();
            let matching: Vec<_> = rows
                .into_iter()
                .filter(|r| r.kind == "core.sigma_check")
                .filter_map(|r| r.data)
                .filter(|v| v["deal_id"] == id)
                .collect();
            if !matching.is_empty() {
                return matching;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("background sigma row did not reach the ledger journal");
    assert_eq!(evidence.len(), 1);
    let row = &evidence[0];
    assert_eq!(row["source"], "buy_plan");
    assert_eq!(row["attempt"], 2);
    assert_eq!(row["plan_at"], json!(plan_at));
    assert_eq!(row["snapshot_at"], json!(snapshot_at));
    assert_eq!(row["direction"], json!(direction));
    assert_eq!(row["sigma_check"], expected);
}
