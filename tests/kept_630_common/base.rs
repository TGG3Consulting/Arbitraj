//! Файл: tests/kept_630_common/base.rs
//! Что делает: окружение площадки Base (OP Stack) для теста отправки решения 630: свой узел, модель газа, оракул L1.
//! Кто вызывает: tests/bsc_dex_send_kept_630.rs. От чего зависит: tests/kept_630_common, tests/route_common.
#![allow(dead_code)]

use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::quote::Quoting;

use super::super::route_common;
use super::{Node, head, start};

/// Площадка Base (OP Stack): сеть узла ещё не сверена, цены газа нет, голова — блок 100; узел отвечает по звонку.
pub async fn base_scene() -> (Quoting, Node) {
    let p = route_common::parts().await;
    let (node, url) = start(None).await;
    let v = || Scope::Venue("base_dex".into());
    for (k, s, val) in [
        ("bsc.node_http_url", v(), json!(url)),
        ("bsc.node_http_rps", v(), json!(1_000)),
        ("http.timeout_ms", Scope::Global, json!(600_000)),
        ("http.body_idle_ms", Scope::Global, json!(600_000)),
        ("http.total_ms", Scope::Global, json!(600_000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("dex.chain", v(), json!("base")),
        ("dex.evm_chain_id", v(), json!(8453)),
        ("dex.gas_mode", v(), json!("op_stack_eip1559")),
        ("dex.op_gas_price_oracle", v(), json!("0x420000000000000000000000000000000000000f")),
        ("dex.op_quote_tx_bytes", v(), json!(210)),
        ("send.tip_mode", v(), json!("fixed")),
        ("send.priority_fee_gwei", v(), json!("0.001")),
        ("send.max_fee_margin_pct", v(), json!("25")),
        ("feed.stale_after_ms", v(), json!(600_000)),
        ("feed.max_block_age_ms", v(), json!(600_000)),
    ] {
        p.ctx.settings.set(k, s, Some(val), "тест").await.unwrap();
    }
    let mut q = p.quoting();
    q.ctx.place = Place { id: "base_dex", all: &["bsc_dex", "base_dex"] };
    q.ctx.chains = Default::default();
    head(&q, 100);
    (q, node)
}
