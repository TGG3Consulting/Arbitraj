//! Файл: tests/ladder_path/scene.rs
//! Что делает: сцена сквозного теста вида с лесенкой (решение 605): окружение площадки DEX на настоящей SQLite с узлом
//! теста (node.rs), настройки DEX — строка справочника config/first_run_dex.json, настройки площадки — числа теста;
//! чтение пулов — pools/load.rs entry. Кошелёк «пробы» — ключ примера EIP-155 (денег на нём нет). Путь пула — path.rs.
//! Кто вызывает: tests/ladder_path_605.rs. От чего зависит: node.rs, arb::venues::bsc_dex. Моков нет.

use alloy_primitives::Address;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use zeroize::Zeroizing;

use arb::core::types::{Asset, PoolRef};
use arb::gateway::contract::VenueKind;
use arb::gateway::events::MarketEvent;
use arb::secrets::crypto::KdfParams;
use arb::settings::accounts::{ROW_DEX_DEX, ROW_PROBE};
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::exec::executor::onchain;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{families, load};
use arb::venues::bsc_dex::quote::select;

use super::node::Node;

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
/// Пример EIP-155 (https://eips.ethereum.org/EIPS/eip-155, «Example») — тестовый ключ, как tests/bsc_dex_accounts.rs.
const KEY: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";

/// Сеть сцены: площадка DEX, адреса расчётной монеты и обёртки, интервал блока, режим газа.
pub struct Net {
    pub place: Place,
    pub chain: &'static str,
    pub chain_id: u64,
    pub gas_mode: &'static str,
    pub block_ms: u64,
    pub cash: Address,
    pub cash_ticker: &'static str,
    pub wrapped: Address,
}

/// Сцена: части площадки и подписка (каналы событий держатся до конца теста).
pub struct Scene {
    pub net: Net,
    pub parts: Parts,
    pub pools: Pools,
    pub node: Node,
    _out: mpsc::Receiver<MarketEvent>,
}

/// Строка справочника «Первый запуск» сети. Паника — строки нет.
pub fn row(net: &str, id: &str) -> Value {
    let all: Value = serde_json::from_str(include_str!("../../config/first_run_dex.json")).unwrap();
    all.as_array().unwrap().iter().find(|r| r["network"] == net && r["id"] == id).unwrap_or_else(|| panic!("{net} {id}")).clone()
}

impl Scene {
    /// Окружение площадки на настоящей SQLite с узлом теста. Паника — сбой хранилища.
    pub async fn new(net: Net, node: Node) -> Scene {
        let d = std::env::temp_dir().join(format!("arb-ladder-{}-{}", net.place.id, node.url.rsplit(':').next().unwrap()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("t.sqlite")).unwrap();
        let journal = Journal::new(db.clone(), broadcast::channel(64).0);
        let settings = Store::load(db, broadcast::channel(64).0, journal.clone()).await.unwrap();
        let ctx = Ctx {
            raw: RawLog::start(d.join("raw"), settings.clone()),
            pace: Default::default(),
            failover: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            place: net.place,
            chains: Default::default(),
            account: None,
            index: Default::default(),
            settings,
            vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
            http: reqwest::Client::new(),
            journal,
        };
        let v = || Scope::Venue(net.place.id.into());
        let wait = if node.recording() { 900_000 } else { 30_000 };
        for (k, scope, val) in [
            ("http.timeout_ms", Scope::Global, json!(wait)),
            ("http.body_idle_ms", Scope::Global, json!(wait)),
            ("http.total_ms", Scope::Global, json!(wait)),
            ("http.max_body_bytes", Scope::Global, json!(100_000_000)),
            ("hooks.allowed_groups", Scope::Global, json!("A+B+C")),
            ("hooks.max_impact_b_pct", Scope::Global, json!("1")),
            ("hooks.max_impact_c_pct", Scope::Global, json!("1")),
            ("tax.max_buy_pct", Scope::Global, json!("5")),
            ("tax.max_sell_pct", Scope::Global, json!("5")),
            ("dex.chain", v(), json!(net.chain)),
            ("dex.evm_chain_id", v(), json!(net.chain_id)),
            ("dex.gas_mode", v(), json!(net.gas_mode)),
            ("dex.block_interval_ms", v(), json!(net.block_ms)),
            ("bsc.node_http_url", v(), json!(node.url)),
            ("bsc.node_http_rps", v(), json!(100_000)),
            ("feed.stale_after_ms", v(), json!(900_000)),
            ("feed.max_block_age_ms", v(), json!(1_000_000_000_000u64)),
            ("venue.quote_asset", v(), json!(net.cash_ticker)),
            ("dex.native_ticker", v(), json!("ETH")),
            ("dex.gas_ticker", v(), json!("ETH")),
            ("dex.native_wrapped", v(), json!(net.wrapped)),
            ("dex.settlement_contract", v(), json!(net.cash)),
            ("dex.intermediate_enabled", v(), json!(true)),
            ("dex.intermediate_tokens", v(), json!([net.wrapped])),
            ("dex.deadline_s", v(), json!(60)),
            ("dex.permit2_expiration_s", v(), json!(600)),
            ("dex.approve_unlimited", v(), json!(true)),
            ("dex.tick_words", v(), json!(2)),
            ("dex.depth_band_pct", v(), json!("2")),
            ("dex.depth_hysteresis_pct", v(), json!("10")),
            ("dex.min_pool_liquidity_usd", v(), json!("1")),
            ("dex.quoter_max_diff_pct", v(), json!("0.5")),
            ("check.probe_usdt", v(), json!("3")),
            ("money.max_per_trade_usd", Scope::VenueDir("dex_dex".into()), json!("100")),
            ("presell.balance_slot_scan", v(), json!(60)),
        ] {
            if let Err(e) = ctx.settings.set(k, scope, Some(val), "тест").await {
                println!("настройка {k}: {e:?}");
            }
        }
        let pw = || Zeroizing::new("pw".into());
        ctx.vault.create(pw(), KDF).await.unwrap();
        ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new(KEY.into())), KDF).await.unwrap();
        let a = ctx.settings.accounts();
        let id = a.reserve_id().await.unwrap();
        a.add(&id, "тест", "wallet.test.key", net.place.id, "тест").await.unwrap();
        for r in [ROW_PROBE, ROW_DEX_DEX] {
            if let Err(e) = a.map_set(r, Some(&id), "тест").await {
                println!("строка {r}: {e:?}");
            }
        }
        if let Some(x) = node.executor() {
            a.set_executor_at(net.place.id, &id, Some(x), "тест").await.unwrap_or_else(|e| panic!("исполнитель: {e:?}"));
        }
        ctx.settings.venue_kinds().set([(net.place.id.to_string(), VenueKind::Dex)]);
        let parts = Parts::new(ctx);
        let asset = |t: &str, a: Address| Asset { chain: None, ticker: t.into(), contract: Some(a) };
        parts.tokens.set(&[asset(net.cash_ticker, net.cash), asset("WETH", net.wrapped)]);
        parts.mids.set(vec![Mid { address: net.wrapped, ticker: "WETH".into() }]);
        // Голова — блок записи: номер и время (как node/heads.rs run → at), от времени — срок транзакции пробы.
        let got = onchain::probe(&parts.ctx).await;
        assert!(got.ok || node.executor().is_none(), "исполнитель: {}", got.details);
        parts.heads.observe(node.block);
        parts.heads.time_since(&parts.ctx, node.block).await.unwrap_or_else(|e| panic!("время блока: {}", e.message));
        let (tx, rx) = mpsc::channel(10_000);
        let pools = parts.pools(tx);
        Scene { net, parts, pools, node, _out: rx }
    }

    /// Настройки DEX из строки справочника (`id@сеть`) и сверх неё. Возвращает: вид. Паника — DEX не подключается.
    pub async fn dex(&self, id: &str, more: &[(&str, Value)]) -> &'static families::Family {
        self.custom(id, &row(self.net.chain, id)["settings"], more).await
    }

    /// DEX под ключом `id@сеть` с настройками `base` (как заведённая вручную) и сверх них (null — не задана). Паника — не подключается.
    pub async fn custom(&self, id: &str, base: &Value, more: &[(&str, Value)]) -> &'static families::Family {
        let key = format!("{id}@{}", self.net.chain);
        let base = base.as_object().unwrap().iter().map(|(k, v)| (k.as_str(), v.clone()));
        for (k, v) in base.chain(more.iter().cloned()).chain([("dex.pool_enabled", json!(true))]) {
            self.parts.ctx.settings.set(k, Scope::Dex(key.clone()), (!v.is_null()).then_some(v), "тест").await.unwrap_or_else(|e| panic!("{k}: {e:?}"));
        }
        families::classify(&self.parts.ctx, &key).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Читает пул на закреплённом блоке и кладёт в реестр. Паника — пул не прочитан.
    pub async fn put(&self, f: &Found, ticker: &str, counter: Address) -> Entry {
        let p = &self.parts;
        let e = load::entry(&p.ctx, &p.tokens, &p.registry, f, ticker, counter, self.node.block)
            .await
            .unwrap_or_else(|e| panic!("{ticker}: чтение пула: {} ({:?})", e.message, e.code));
        p.registry.put(e.clone());
        e
    }

    /// Обычный пул Uniswap V3 сети — курс и источник встречного токена пробы.
    pub async fn v3(&self, dex: &str, pool: &str, (coin, counter): (Address, Address), fee: u32, spacing: i32) {
        let family = self.dex(dex, &[]).await;
        let (token0, token1) = (coin.min(counter), coin.max(counter));
        let reference = PoolRef::Contract(pool.parse().unwrap());
        let f = Found { family, reference, token0, token1, coin, fee_pips: Some(fee), tick_spacing: Some(spacing), bin_step: None, key: None, hooks: None };
        let e = self.put(&f, "V3", counter).await;
        let (p, dec) = (&self.parts, self.parts.tokens.decimals(&self.parts.ctx, self.net.cash).await.unwrap());
        println!("пул курса {pool}: {:?}", select::deep_side(&p.ctx, &p.registry, &p.tokens, &e, dec, select::Need::Any));
    }
}
