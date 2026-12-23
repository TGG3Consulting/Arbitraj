//! Файл: tests/qpause_581_order/stand.rs
//! Что делает: решение 581 (Б1) — стенд одного пула записи tests/data/qpause_581_order: настоящие окружение, токены и
//! реестр бота, узел — tests/qpause_581_order/node.rs, настройки DEX — из config/first_run_dex.json. Пара лесенки со стороны
//! монеты — только выходы покупки (dex.pmm_ladder_counter = нет): курс монеты к USDT в записи не нужен.
//! Кто вызывает: tests/qpause_581_order.rs, tests/qpause_581_fit.rs.
//! От чего зависит: arb::venues::bsc_dex::{parts, pools}, tests/route_common (ctx).
//! Настройки (задаёт stand): узел — петля; http.*, verify.*, dex.* площадки eth_dex.

use std::sync::Arc;

use alloy_primitives::Address;
use arb::core::types::{Asset, PoolRef};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::{families, load, order_read};
use serde_json::{Value, json};

use super::node::Node;
use super::route_common;

/// Стенд одного пула записи: окружение, узел, фоновая запись на N, блок H.
pub struct Stand {
    pub p: Parts,
    pub node: Node,
    pub bg: Entry,
    pub h: u64,
}

/// Настройка теста.
async fn set(p: &Parts, name: &str, scope: Scope, v: &Value) {
    p.ctx.settings.set(name, scope, Some(v.clone()), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

/// Стенд пула `c` записи `rec` при dex.load_batch = `width`: фон прочитан на N, код контрактов на H сверен, счёт — с нуля.
pub async fn stand(rec: &Arc<Value>, c: &Value, width: u64) -> Stand {
    let (node, url) = Node::start(rec.clone()).await;
    let mut ctx = route_common::ctx().await;
    ctx.place = Place { id: "eth_dex", all: &["eth_dex"] };
    let p = Parts::new(ctx);
    for (k, v) in [("http.timeout_ms", 20_000), ("http.body_idle_ms", 20_000), ("http.total_ms", 40_000), ("http.max_body_bytes", 10_000_000)] {
        set(&p, k, Scope::Global, &json!(v)).await;
    }
    for (k, v) in [
        ("dex.chain", json!("ethereum")),
        ("dex.evm_chain_id", json!(1)),
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(100_000)),
        ("dex.multicall3", json!("0xca11bde05977b3631167028862be2a173976ca11")),
        ("dex.native_wrapped", json!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2")),
        ("dex.load_batch", json!(width)),
        ("dex.tick_words", rec["tickWords"].clone()),
        ("dex.quoter_max_diff_pct", json!("1")),
        ("venue.quote_asset", json!("USDT")),
        ("verify.max_staleness_blocks", json!(5)),
        ("verify.max_price_drift_pct", json!("1")),
        ("verify.timeout_ms", json!(30_000)),
        ("exec.dex_slippage_pct", json!("0.5")),
        ("feed.stale_after_ms", json!(600_000)),
        // Узел теста — петля: порог возраста головы обязателен; время блока — из записи, поэтому порог в годах.
        ("feed.max_block_age_ms", json!(1_000_000_000_000u64)),
    ] {
        set(&p, k, Scope::Venue("eth_dex".into()), &v).await;
    }
    let no = json!(false);
    let dex = c["dex"].as_str().unwrap();
    let cfg: Value = serde_json::from_str(include_str!("../../config/first_run_dex.json")).unwrap();
    let row = cfg.as_array().unwrap().iter().find(|e| e["id"] == dex).unwrap();
    for (k, v) in row["settings"].as_object().unwrap() {
        let v = if k == "dex.pmm_ladder_counter" { &no } else { v };
        set(&p, k, Scope::Dex(dex.into()), v).await;
    }
    let addr = |k: &str| c[k].as_str().unwrap().parse::<Address>().unwrap();
    let (usdt, coin) = (addr("usdt"), addr("coin"));
    p.tokens.set(&[Asset { chain: None, ticker: "USDT".into(), contract: Some(usdt) }]);
    for (t, d) in [usdt, coin].into_iter().zip(c["decimals"].as_array().unwrap()) {
        p.tokens.remember_decimals(t, d.as_u64().unwrap() as u8);
    }
    let found = Found {
        family: families::make(dex, row["settings"]["dex.kind"].as_str().unwrap()).unwrap(),
        reference: PoolRef::Singleton { manager: addr("manager"), id: c["id"].as_str().unwrap().parse().unwrap() },
        token0: usdt.min(coin),
        token1: usdt.max(coin),
        coin,
        fee_pips: None,
        tick_spacing: None,
        bin_step: None,
        key: None,
        hooks: None,
    };
    let bg = load::entry(&p.ctx, &p.tokens, &p.registry, &found, "X", usdt, rec["n"].as_u64().unwrap()).await.unwrap();
    p.registry.put(bg.clone());
    let s = Stand { p, node, bg, h: rec["h"].as_u64().unwrap() };
    s.off().await; // код контрактов на H сверен — дальше счёт без разовых чтений
    s.node.take();
    s
}

impl Stand {
    /// Чтение на H без формулы — как до решения 581.
    pub async fn off(&self) -> Entry {
        order_read::off(self.full()).await
    }
    /// Фоновое чтение на H.
    pub async fn full(&self) -> Entry {
        load::refresh(&self.p.ctx, &self.p.tokens, &self.p.registry, &self.bg, self.h).await.unwrap()
    }
    /// Чтение перед сделкой на H при фоне из реестра `reg`.
    pub async fn order_in(&self, reg: &Registry) -> Entry {
        order_read::refresh(&self.p.ctx, &self.p.tokens, reg, &self.bg, self.h).await.unwrap()
    }
    /// То же при фоне стенда.
    pub async fn order(&self) -> Entry {
        self.order_in(&self.p.registry).await
    }
    /// Дошла ли до журнала причина `why` потери формулы (строку пишет отдельная задача — ждём до 5 с).
    pub async fn journaled(&self, why: &str) -> bool {
        for _ in 0..50 {
            let rows = self.p.ctx.journal.list(100, None).await.unwrap();
            if rows.iter().any(|r| r.kind == order_read::KIND && r.message.contains(why)) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        false
    }
}
