mod kept_630_common;
mod route_common;
use arb::core::types::Side;
use arb::gateway::frozen::FrozenQuote;
use rust_decimal::Decimal;
use std::time::{Duration, Instant};
#[test]
fn wallet_time() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    rt.block_on(async {
        let (q, _node) = kept_630_common::scene(Some(Duration::from_millis(1))).await;
        for i in 0..3 { let r = q.quote(&kept_630_common::cake(), Side::Sell, Decimal::from(400)).await; println!("@@ живая {i}: {:?}", r.map(|q| q.avg_price).map_err(|e| e.message)); }
        let mut take = vec![]; let mut first = vec![]; let mut next = vec![];
        for i in 0..200 {
            let a = Instant::now();
            let s = arb::venues::bsc_dex::frozen::take(q.clone(), &kept_630_common::cake(), Side::Sell).unwrap();
            take.push(a.elapsed());
            let a = Instant::now(); let r = s.quote(Decimal::from(400)).await; first.push(a.elapsed());
            let a = Instant::now(); let _ = s.quote(Decimal::from(300)).await; next.push(a.elapsed());
            if i == 0 { println!("@@ снимок: {:?}", r.map(|q| q.avg_price).map_err(|e| e.message)); }
        }
        for (n, mut v) in [("снимок", take), ("первая котировка", first), ("вторая", next)] { v.sort(); println!("@@ {n}: медиана {:?}, 95 % {:?}", v[100], v[190]); }
    });
    rt.shutdown_background();
}
