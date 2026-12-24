//! Файл: tests/private_buy_common/mod.rs
//! Что делает: сцена тестов решения 627 (закрытая отправка покупок Ethereum): площадка DEX выбранной сети на настоящей
//! SQLite, кошелёк с ключом из примера EIP-155, локальный узел и локальные адреса каналов. Узел и каналы записывают тела
//! запросов как есть (node.rs). Наружу ничего не уходит.
//! Кто вызывает: tests/{private_buy_*_627, sequencer_endpoint_627}.rs. От чего зависит: axum, arb::venues::bsc_dex. Настройки: числа сцены.
#![allow(dead_code, unused_imports)]

mod node;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

use arb::core::types::{Asset, Side, TradeRequest};
use arb::gateway::errors::GatewayResult;
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use arb::venues::bsc_dex::closed::{builders, path};
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::exec::txs::{Done, Env};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
pub use node::{Fate, Wire, raw_of};

pub const BUNDLE_HASH: &str =
    r#"{"result":{"bundleHash":"0x164d7d41f24b7f333af3b4a70b690cf93f636227165ea2b699fbb7eed09c46c7"},"error":null,"id":1}"#;
pub const HEAD: u64 = 24_000_000;
pub const NONCE: u64 = 7;
const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Сеть сцены: площадка, chainId, id сети, модель газа, монета газа.
#[derive(Clone, Copy)]
#[rustfmt::skip]
pub struct Net {
    pub place: &'static str, pub all: &'static [&'static str], pub chain_id: u64,
    pub chain: &'static str, pub gas_mode: &'static str, pub ticker: &'static str,
}

pub const BSC: Net = Net { place: "bsc_dex", all: &["bsc_dex"], chain_id: 56, chain: "bsc", gas_mode: "legacy", ticker: "BNB" };
pub const ETH: Net =
    Net { place: "eth_dex", all: &["eth_dex"], chain_id: 1, chain: "ethereum", gas_mode: "ethereum_eip1559", ticker: "ETH" };

pub async fn set(c: &Ctx, name: &str, scope: Scope, v: Value) {
    c.settings.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

/// Включает канал `id` на локальный адрес сцены. `chain` — channel.chain (None — не задана, как у каналов BSC).
pub async fn channel_on(c: &Ctx, url: &str, id: &str, method: &str, chain: Option<&str>) {
    let s = || Scope::Channel(id.into());
    for (name, v) in [
        ("channel.enabled", json!(true)), ("channel.url", json!(format!("{url}/send/{id}"))), ("channel.method", json!(method)),
        ("channel.min_gas_price_gwei", json!("0.05")), ("channel.tip_enabled", json!(false)),
    ] {
        set(c, name, s(), v).await;
    }
    if let Some(chain) = chain {
        set(c, "channel.chain", s(), json!(chain)).await;
    }
}

/// Сцена сети `net`. Возвращает: записи отправок, адрес сервера, окружение и очередь кошелька.
pub async fn scene(net: Net, name: &str) -> (Arc<Wire>, String, Env, Nonces) {
    let (wire, url) = node::start(net.chain_id).await;
    let dir = std::env::temp_dir().join(format!("arb-private-buy-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db, broadcast::channel(64).0, journal.clone()).await.unwrap();
    let c = Ctx {
        raw: RawLog::start(dir.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place { id: net.place, all: net.all },
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    };
    for (name, n) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 5000), ("http.max_body_bytes", 1_000_000)] {
        set(&c, name, Scope::Global, json!(n)).await;
    }
    let mut rows = vec![
        ("dex.chain", json!(net.chain)), ("dex.evm_chain_id", json!(net.chain_id)), ("dex.gas_mode", json!(net.gas_mode)),
        ("dex.gas_ticker", json!(net.ticker)), ("bsc.node_http_url", json!(format!("{url}/node"))),
        ("bsc.node_http_rps", json!(100_000)), ("send.gas_price_markup_pct", json!("0")), ("send.gas_limit_margin_pct", json!("20")),
        ("send.max_wait_blocks", json!(5)), ("send.bundle_max_blocks", json!(2)), ("send.cancel_gas_bump_pct", json!("12.5")),
        ("send.cancel_max_gas_gwei", json!("5")), ("send.cancel_max_attempts", json!(3)), ("send.queue_max_wait_s", json!(30)),
        ("send.replaced_confirm_blocks", json!(3)), ("send.deposit_confirmations", json!(1)),
        ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)),
    ];
    if net.gas_mode != "legacy" {
        rows.extend([("send.tip_mode", json!("fixed")), ("send.priority_fee_gwei", json!("0.1")), ("send.max_fee_margin_pct", json!("25"))]);
    }
    for (name, v) in rows {
        set(&c, name, Scope::Venue(net.place.into()), v).await;
    }
    let pw = || Zeroizing::new("local-fixture".into());
    c.vault.create(pw(), KDF).await.unwrap();
    c.vault.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), KDF).await.unwrap();
    c.settings.accounts().add("w1", "w1", "wallet.w1.key", &format!("{}:w1", net.place), "тест").await.unwrap();

    let env = Env {
        ctx: c.with_account("w1"),
        heads: Default::default(), stats: Default::default(), gas: Default::default(),
        inflows: Default::default(), allow: Default::default(), wake: Default::default(),
    };
    // Голова стоит на HEAD, пока отправки не было, — предел блока бандла в записи один и тот же; потом растёт.
    let (heads, w) = (env.heads.clone(), wire.clone());
    tokio::spawn(async move {
        for number in HEAD.. {
            let millis = chrono::Utc::now().timestamp_millis() as u64;
            heads.remember_time(number, BlockTime { secs: millis / 1000, millis });
            heads.observe(number);
            while w.posts.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    env.heads.watch().wait_for(|h| h.is_some()).await.unwrap();
    (wire, url, env, Nonces::default())
}

/// Ethereum: открытый канал и все пять строителей включены и отвечают «принят», бандл — на один блок, предел невходов не мешает.
pub async fn builders_on(name: &str) -> (Arc<Wire>, Env, Nonces) {
    let (w, url, env, nonces) = scene(ETH, name).await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    for (name, n) in [("send.bundle_max_blocks", 1), ("send.private_miss_max", 100), ("send.private_miss_pause_s", 600)] {
        set(&env.ctx, name, Scope::Venue(ETH.place.into()), json!(n)).await;
    }
    for b in &builders::ALL {
        channel_on(&env.ctx, &url, b.id, "bundle", None).await;
    }
    reply_all(&w, 200, BUNDLE_HASH);
    (w, env, nonces)
}

/// Все строители отвечают так.
pub fn reply_all(w: &Wire, status: u16, text: &str) {
    for b in &builders::ALL {
        w.replies.lock().unwrap().insert(b.id.into(), (status, text.into()));
    }
}

/// Монета сцены: у каждой метки своя монета и свои данные обмена (разные хеши — проверки в памяти процесса не путаются).
pub fn coin(tag: u8) -> Asset {
    Asset { chain: None, ticker: "DMTR".into(), contract: Some(Address::repeat_byte(tag)) }
}

/// Обмен записи 0xdeadbeef.
pub async fn swap(env: &Env, nonces: &Nonces, side: Side) -> GatewayResult<Done> {
    swap_of(env, nonces, side, 0xef).await
}
/// Обмен стороны `side` тем путём, который выберет адаптер, — до 20 с.
pub async fn swap_of(env: &Env, nonces: &Nonces, side: Side, tag: u8) -> GatewayResult<Done> {
    let req = TradeRequest {
        venue: env.ctx.venue(), asset: coin(tag),
        side, qty: Decimal::ONE, worst_price: Decimal::ONE, deal_id: "д627".into(), route: None, exit_position: false, remeasure: None,
    };
    let (parse, slot) = (Default::default(), nonces.acquire(&env.ctx).await?);
    let call = (Address::repeat_byte(0x42), vec![0xde, 0xad, 0xbe, tag].into(), U256::ZERO);
    let run = |req: TradeRequest| async move { path::submit(env, &slot, call, None, None, (&req, &parse)).await };
    let send = path::trade(&env.ctx, req, run);
    tokio::time::timeout(Duration::from_secs(20), send).await.expect("итог обмена не пришёл")
}

/// Ждёт не меньше `n` отправок (они параллельны) и отдаёт по порядку.
pub async fn posts_until(w: &Wire, n: usize) -> Vec<(String, Value)> {
    for _ in 0..500 {
        if w.posts.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    w.posts.lock().unwrap().clone()
}

/// Ровно `n` отправок по каналам.
pub async fn posts(w: &Wire, n: usize) -> BTreeMap<String, Value> {
    let all = posts_until(w, n).await;
    assert_eq!(all.len(), n, "лишняя или пропавшая отправка: {all:?}");
    all.into_iter().collect()
}
