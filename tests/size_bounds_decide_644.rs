//! Файл: tests/size_bounds_decide_644.rs
//! Что проверяет: решение 644 — настройка size.bounds_by_rules на всём пути решения настоящего ядра (биржа → DEX, записи CAKE
//! 23.11): расчёт кандидата (size_topup.rs decide) с ней и без неё даёт тот же ответ, а DEX спрашивает реже; предпроверка и
//! refit (decide_capped) настройки не видят — те же котировки и тот же текст. Часть Б (size.loss_check = count) ответа не меняет.
//! Сцен две: запись как есть — отказ; в пуле на 5 % больше USDT — сделка проходит (придумано: в записи прибыльной нет).
//! Кто вызывает: cargo test. От чего зависит: tests/{size_common, sieve_common}, size_bounds_decide_644/stand.rs.

#[path = "size_common/cost_recording.rs"]
#[allow(dead_code)]
mod cost_recording;
mod sieve_common;
mod size_common;
#[path = "size_bounds_decide_644/stand.rs"]
mod stand;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use alloy_primitives::U256;
use arb::core::dry::Mode;
use arb::core::profit::Verdict;
use arb::core::size_curve::size_source::decide_capped;
use arb::core::size_rules::NAME;
use arb::core::types::PoolState;
use arb::core::{size_loss_run, size_topup};
use serde_json::json;
use sieve_common::Way;
use size_common::d;

/// Ответ без счёта точек: у отказа — причина до скобки, у сделки — границы.
fn short(v: &Verdict) -> String {
    match v {
        Verdict::Reject { reason, .. } => reason.split(" (").next().unwrap().to_string(),
        Verdict::Accept(c) => {
            let s = c.size.as_ref().unwrap();
            format!("сделка, отрезок {}–{}", s.min_qty, s.max_qty)
        }
    }
}

fn full(v: &Verdict) -> String {
    match v {
        Verdict::Reject { reason, .. } => reason.clone(),
        Verdict::Accept(c) => format!("{} {} {:?}", c.qty, c.profit_usd, c.size),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn setting_keeps_the_verdict_and_asks_dex_less() {
    for (name, more, want) in [("as-is", 100u64, "ниже порога"), ("rich", 105, "сделка")]
    {
        let (mut rec, _) = cost_recording::recording().await;
        if let PoolState::V2 { reserve1, .. } = &mut rec.pool.pool.state {
            *reserve1 = *reserve1 * U256::from(more) / U256::from(100);
        }
        let rec = Arc::new(rec);
        let dir = std::env::temp_dir().join(format!("arb_644_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = sieve_common::core(&dir).await;
        let asked = stand::open(&core, rec.clone()).await;
        let way = sieve_common::dir(Way::CexDex);
        let cx = || {
            Some(Box::new(sieve_common::cx(
                &rec,
                Way::CexDex,
                d("0"),
                d("1"),
            )))
        };
        let mode = Mode::Dry(Ok(d("50")));
        let mut seen = vec![];
        for on in [None, Some(json!(true))] {
            stand::set(&core, NAME, None, on).await;
            let start = asked.load(Relaxed);
            let from = Instant::now();
            let cand = size_topup::decide(&core, &way, &mode, cx(), from);
            let cand = Box::pin(cand).await;
            let mid = asked.load(Relaxed);
            let pre = decide_capped(&core, &way, &mode, None, None, cx(), None);
            let pre = Box::pin(pre).await;
            seen.push((cand, mid - start, full(&pre), asked.load(Relaxed) - mid));
        }
        let [(old, dex, pre, pre_dex), (new, dex_on, pre_on, pre_dex_on)] = &seen[..] else {
            unreachable!()
        };
        println!("{name}: {}; котировок DEX {dex} → {dex_on}", short(old));
        assert!(short(old).contains(want), "{name}: {}", full(old));
        assert_eq!(short(old), short(new), "{name}");
        if let (Verdict::Accept(a), Verdict::Accept(b)) = (old, new) {
            assert!(b.profit_usd >= a.profit_usd, "{} и {}", a.qty, b.qty);
        }
        assert!(*dex > 40 && dex_on * 100 < dex * 75, "{dex} → {dex_on}");
        assert_eq!((pre, pre_dex), (pre_on, pre_dex_on), "предпроверка, {name}");
        // Часть Б: короткая проверка только считает — ответ тот же, новых объёмов не больше двух (по две котировки).
        stand::set(&core, size_loss_run::NAME, None, Some(json!("count"))).await;
        let start = asked.load(Relaxed);
        let cand = size_topup::decide(&core, &way, &mode, cx(), Instant::now());
        let counted = Box::pin(size_loss_run::watch(&core, &way, cand)).await;
        assert_eq!(short(&counted), short(new), "{name}");
        assert!(asked.load(Relaxed) - start <= dex_on + 4, "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
