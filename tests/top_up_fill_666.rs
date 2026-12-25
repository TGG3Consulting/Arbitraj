//! Файл: tests/top_up_fill_666.rs
//! Что проверяет: решение 666 — core/costs_source.rs Live::fillable на настоящем ядре: доля глубины B у докупки, когда впереди
//! монеты своей идущей сделки. Сумма «дробь в 28 знаков + монеты впереди» теряет последний знак, и докупка получала ложное
//! «глубины хватает на … из …» (VR eth_dex → mexc 25.12, 12:29–12:31). Стакан — запись BingX CAKE (стакана VR в журнале нет) с
//! придуманным глубоким уровнем в конце. Настоящая нехватка и расчёт без идущих сделок — как раньше.
//! Кто вызывает: cargo test. От чего зависит: tests/{size_common, sieve_common}, size_bounds_decide_644/stand.rs.

#[path = "size_common/cost_recording.rs"]
#[allow(dead_code)]
mod cost_recording;
mod sieve_common;
mod size_common;
#[path = "size_bounds_decide_644/stand.rs"]
mod stand;

use std::sync::Arc;

use arb::core::costs_quote::enough_qty;
use arb::core::costs_source::{Live, Source as _};
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::types::PriceLevel;
use arb::core::{coin_ride, ledger, ride_quote};
use rust_decimal::Decimal;
use serde_json::json;
use sieve_common::Way;
use size_common::d;

#[tokio::test(flavor = "multi_thread")]
async fn top_up_is_not_refused_for_a_lost_digit() {
    let (mut rec, _) = cost_recording::recording().await;
    let last = rec.bids.last().unwrap().price;
    rec.bids.push(PriceLevel {
        price: last / d("2"),
        qty: d("1000000"),
    });
    let depth: Decimal = rec.bids.iter().map(|l| l.qty).sum();
    let dir = std::env::temp_dir().join(format!("arb_666_top_up_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    stand::open(&core, Arc::new(rec)).await;
    stand::set(&core, coin_ride::TOP_UP, None, Some(json!(true))).await;
    let way = sieve_common::dir(Way::DexCex);
    let live = Live {
        core: &core,
        src: None,
    };
    let h = d("0.7");
    // Объёмы живых отказов и сетка вокруг них.
    let sizes: Vec<Decimal> = [16_382i64, 11_475, 9_340]
        .into_iter()
        .chain((5_000..=20_000).step_by(37))
        .map(|c| Decimal::new(c, 2) / h)
        .collect();
    // Идущих сделок нет: прежний путь.
    assert_eq!(ride_quote::sell_ahead(&core, &way).unwrap(), Decimal::ZERO);
    for &qty in &sizes {
        assert_eq!(live.fillable(&way, true, qty).await.unwrap(), qty);
    }
    // Первая сделка группы продаёт на той же бирже раньше нас.
    let off = d("8000");
    let mut first = Deal::new("D1".into(), way.clone(), json!({}), d("1"));
    first.group = Some(Box::new(DealGroup::new("D1")));
    first.step = Step::Selling;
    first.at = way.sell_on.clone();
    first.qty = off;
    coin_ride::admit(&core, &way).unwrap();
    ledger::save(&core, &first).await;
    coin_ride::board(&core, &way, "D1", Some("D1".into()));
    assert_eq!(ride_quote::sell_ahead(&core, &way).unwrap(), off);
    let mut lost = 0;
    for &qty in &sizes {
        lost += u32::from(qty + off - off < qty);
        let got = live.fillable(&way, true, qty).await.unwrap();
        assert_eq!(got, qty);
        enough_qty("mexc", got, qty).unwrap();
    }
    assert!(lost > 0, "знак должен теряться: иначе проверять нечего");
    // Ровно вся глубина — хватает; на тысячную больше — отказ на настоящий остаток.
    let left = depth - off;
    assert_eq!(live.fillable(&way, true, left).await.unwrap(), left);
    let more = left + d("0.001");
    let got = live.fillable(&way, true, more).await.unwrap();
    assert_eq!(got, left);
    assert!(enough_qty("mexc", got, more).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
