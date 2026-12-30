//! Черновой замер П4.2 (в ветку решения не кладётся): снимок пулов и котировка по нему на записанных пулах CAKE (routes_2026-10-29).
mod route_common;
use arb::core::types::*;
use arb::gateway::frozen::FrozenQuote;
use rust_decimal::Decimal;
use std::time::Instant;

#[tokio::test(flavor = "multi_thread")]
async fn wallet_time() {
    let p = route_common::parts().await;
    route_common::mids_checked(&p);
    let cake = Asset { chain: None, ticker: "CAKE".into(), contract: Some(route_common::CAKE) };
    for i in 0..6 {
        let a = Instant::now();
        let snap = arb::venues::bsc_dex::frozen::take(p.quoting(), &cake, Side::Sell);
        let b = a.elapsed();
        let snap = match snap { Ok(s) => s, Err(e) => { println!("@@ снимок: {}", e.message); return; } };
        let c = Instant::now();
        let q = snap.quote(Decimal::from(400)).await;
        println!("@@ {i}: снимок {b:?}, котировка {:?}, {:?}", c.elapsed(), q.map(|q| q.avg_price).map_err(|e| e.message));
        let c = Instant::now();
        let live = p.quoting().quote(&cake, Side::Sell, Decimal::from(400)).await;
        println!("@@ {i}: живая {:?} {:?}", c.elapsed(), live.map(|q| q.avg_price).map_err(|e| e.message));
    }
}
