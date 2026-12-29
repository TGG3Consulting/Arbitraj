//! Файл: tests/wallet_address_622_common/market.rs
//! Что делает: стенд решения 622 (К23) — подписка bsc_dex на рынок через узел-петлю: eth_chainId (сеть BSC) и
//! eth_blockNumber, прочее — ошибка метода; `dead` — на всё 503.
//! Кто вызывает: tests/wallet_address_622.rs, tests/wallet_address_622_gate.rs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use arb::api::state::AppState;
use arb::core::types::{Asset, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use axum::http::StatusCode;
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Узел-петля.
pub struct Node {
    pub url: String,
    /// Сколько раз спросили сеть узла (сверка перед каждой подпиской).
    pub asked: Arc<AtomicUsize>,
    pub dead: Arc<AtomicBool>,
}

pub async fn node() -> Node {
    let (asked, dead) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let (n, off) = (asked.clone(), dead.clone());
    let answer = move |Json(b): Json<Value>| {
        let result = match b["method"].as_str() {
            _ if off.load(Ordering::SeqCst) => Err(StatusCode::SERVICE_UNAVAILABLE),
            Some("eth_chainId") => {
                n.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"jsonrpc": "2.0", "id": b["id"], "result": "0x38"}))
            }
            Some("eth_blockNumber") => Ok(json!({"jsonrpc": "2.0", "id": b["id"], "result": "0x7b936ae"})),
            _ => Ok(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32601, "message": "method not found"}})),
        };
        async move { result.map(Json) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(answer))).await.unwrap() });
    Node { url, asked, dead }
}

/// Настройки подписки площадки `venue` на рынок через узел `url`.
pub async fn settings(st: &AppState, venue: &str, (chain, id): (&str, u64), url: &str, stale_ms: u64) {
    let own = Scope::Venue(venue.into());
    for (k, scope, v) in [
        ("http.timeout_ms", Scope::Global, json!(60000)),
        ("http.body_idle_ms", Scope::Global, json!(60000)),
        ("http.total_ms", Scope::Global, json!(60000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("venue.quote_asset", own.clone(), json!("USDT")),
        ("dex.chain", own.clone(), json!(chain)),
        ("dex.evm_chain_id", own.clone(), json!(id)),
        ("dex.pools_per_sub", own.clone(), json!(50)),
        ("bsc.blocks_poll_ms", own.clone(), json!(200)),
        ("feed.stale_after_ms", own.clone(), json!(stale_ms)),
        ("bsc.node_http_rps", own.clone(), json!(100)),
        ("bsc.node_http_url", own.clone(), json!(url)),
    ] {
        st.settings.set(k, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{k}: {e}"));
    }
}

/// Список монет подписки: только расчётная монета (пулов нет).
pub fn usdt() -> Vec<arb::core::types::Pair> {
    let contract = Some("0x55d398326f99059fF775485246999027B3197955".parse().unwrap());
    let coin = Asset { chain: None, ticker: "USDT".into(), contract };
    vec![arb::core::types::Pair::for_test(&coin, arb::core::types::Cash::Base)]
}

/// Канал событий ядра, который читают до конца.
pub fn sink() -> mpsc::Sender<arb::gateway::events::MarketEvent> {
    let (out, mut events) = mpsc::channel(256);
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    out
}

/// Подписка bsc_dex на рынок через узел-петлю.
pub async fn market(st: &AppState, p: &Parts, node: &Node, stale_ms: u64) {
    settings(st, "bsc_dex", ("bsc", 56), &node.url, stale_ms).await;
    let dex = st.registry.get(&VenueId(p.ctx.place.id.into())).await.unwrap();
    dex.subscribe_market(usdt(), vec![], sink()).await.unwrap();
}

/// Ждёт запись журнала с текстом (≤ 20 с). Возвращает: журнал.
pub async fn journal_has(st: &AppState, text: &str) -> Value {
    let wait = async {
        loop {
            let rows = json!(st.journal.list(1000, None).await.unwrap());
            if rows.to_string().contains(text) {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait).await.unwrap_or_else(|_| panic!("в журнале нет «{text}»"))
}
