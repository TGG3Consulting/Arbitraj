//! Файл: tests/ride_680_common/mod.rs
//! Что делает: стенд тестов решения 680 — настоящее ядро, настоящий адаптер DEX на записанных пулах CAKE 29.10
//! (tests/route_common) с кошельком и локальный узел: котировка продажи идёт целиком (выбор маршрута, газ, разрешения), как
//! в бою, через costs_quote::fetch и ride_quote::sell_after. Подбор объёма на этом стенде — search.rs (подключает ride_pair_680.rs).
//! Данные: пулы — запись; ответы узла — node.rs. Ключ кошелька — пример из текста EIP-155 (байт 0x46 × 32), денег на нём нет.
//! У ядра и адаптера отдельные настройки: смена настроек ядра на пулы адаптера не действует (как tests/cross_common).
//! Кто вызывает: tests/ride_pair_{680,cancel_680,places_680,stack_680,latency_680}.rs.
//! От чего зависит: tests/route_common, arb::core, arb::venues::{bingx, bsc_dex}, node.rs.
#![allow(dead_code)]

pub mod node;

use std::sync::Arc;

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

use arb::core::Core;
use arb::core::deps::Deps;
use arb::core::size::Fail;
use arb::core::types::{Asset, Direction, Quote, VenueId};
use arb::gateway::calc_share::{self, Share};
use arb::gateway::registry::Registry;
use arb::gateway::urgency::{self, Urgency};
use arb::notify::dispatch::Notifier;
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;

use crate::route_common::{self, CAKE};
use node::Node;

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
const SECRET: &str = "wallet.test.key";
/// Голова цепочки стенда.
const HEAD: u64 = 130_521_896;

/// Пределы мест счёта: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc.
pub type Places = (u64, u64, u64);

/// Стенд: ядро, части адаптера DEX (общие с тем, что в шлюзе), узел, направление bingx → bsc_dex.
pub struct Stand {
    pub core: Core,
    pub p: Parts,
    pub node: Node,
    pub dir: Direction,
}

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// CAKE записи пулов.
pub fn cake() -> Asset {
    Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) }
}

async fn global(s: &Store, name: &str, v: Value) {
    s.set(name, Scope::Global, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Настройка площадки DEX у адаптера. Паника — настройка не принята.
pub async fn dex_set(p: &Parts, name: &str, v: Value) {
    let at = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(name, at, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Общие для ядра и адаптера настройки: пределы мест.
pub async fn places(s: &Store, (total, deal, calc): Places) {
    for (n, v) in [("cpu.threads_max", total), ("cpu.reserve_deal", deal), ("cpu.reserve_calc", calc)] {
        global(s, n, json!(v)).await;
    }
}

/// Кошелёк «тест» в настройках. Возвращает: его id.
async fn wallet(s: &Store) -> String {
    let a = s.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "тест", SECRET, "bsc_dex", "тест").await.unwrap();
    let row = a.row_key("bingx", "bsc_dex").into_owned();
    a.map_set(&row, Some(&id), "тест").await.unwrap();
    id
}

/// Адаптер DEX записи: пулы, кошелёк, газ, узел. Принимает: режим роутера, пределы мест, адрес узла.
async fn dex(p: Parts, router: &str, at: Places, url: &str) -> Parts {
    route_common::channel(&p, "club48", "bundle").await;
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), KDF).await.unwrap();
    p.ctx.vault.change(pw(), SECRET, Some(Zeroizing::new("46".repeat(32))), KDF).await.unwrap();
    places(&p.ctx.settings, at).await;
    for (n, v) in [
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(1_000)),
        ("http.timeout_ms", json!(600_000)),
        ("http.body_idle_ms", json!(600_000)),
        ("http.total_ms", json!(600_000)),
        ("http.max_body_bytes", json!(1_000_000)),
    ] {
        global(&p.ctx.settings, n, v).await;
    }
    for (n, v) in [
        ("dex.router_mode", json!(router)),
        ("dex.swap_mode", json!("direct")),
        ("dex.gas_mode", json!("legacy")),
        ("send.gas_price_markup_pct", json!("0")),
        ("dex.approve_unlimited", json!(true)),
        ("dex.permit2_expiration_s", json!(86_400)),
        ("feed.stale_after_ms", json!(600_000)),
        ("feed.max_block_age_ms", json!(600_000)),
    ] {
        dex_set(&p, n, v).await;
    }
    let now = u64::try_from(Utc::now().timestamp_millis()).unwrap();
    p.heads.observe(HEAD);
    p.heads.remember_time(HEAD, BlockTime { secs: now / 1000, millis: now });
    p
}

/// Собирает стенд. Принимает: имя (папка), режим роутера, пределы мест. Паника — стенд не собрался.
pub async fn stand(name: &str, router: &str, at: Places) -> Stand {
    stand_of(name, router, at, route_common::parts().await, cake()).await
}

/// Как stand, но на переданных пулах и монете (замер памяти ahead, ветка test/ahead-memo-bench).
pub async fn stand_of(name: &str, router: &str, at: Places, pools: Parts, asset: Asset) -> Stand {
    let (node, url) = Node::start().await;
    let p = dex(pools, router, at, &url).await;
    let c = route_common::ctx().await;
    places(&c.settings, at).await;
    assert_eq!(wallet(&p.ctx.settings).await, wallet(&c.settings).await, "id кошелька у ядра и адаптера");
    let dir = std::env::temp_dir().join(format!("arb-680-{name}-{router}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (changes, _) = broadcast::channel(64);
    let core = Core::start(Deps {
        gw: Registry::new(),
        settings: c.settings.clone(),
        journal: c.journal.clone(),
        notifier: Notifier {
            http: reqwest::Client::new(),
            settings: c.settings.clone(),
            vault: c.vault.clone(),
            journal: c.journal.clone(),
        },
        db: c.journal.db().clone(),
        changes,
        buffer: 64,
        data_dir: dir,
    })
    .await;
    let bingx = arb::venues::bingx::ctx::Ctx {
        settings: c.settings.clone(),
        vault: c.vault.clone(),
        http: reqwest::Client::new(),
        journal: c.journal.clone(),
        raw: c.raw.clone(),
        taps: Default::default(),
    };
    let gw = &core.inner.deps.gw;
    gw.register(Arc::new(arb::venues::bingx::Bingx::new(bingx))).await;
    gw.register(Arc::new(BscDex::of(p.clone()))).await;
    let dir = Direction { asset, buy_on: VenueId("bingx".into()), sell_on: VenueId("bsc_dex".into()) };
    Stand { core, p, node, dir }
}

/// Работа как точка подбора кандидата: класс Trade и короб (как size_memo.rs и candidates.rs). Ошибок нет.
pub async fn as_point<F: Future>(work: F) -> F::Output {
    let share = Arc::new(Share::new(true, true));
    urgency::scope(Urgency::Trade, calc_share::scope(share, work)).await
}

/// Котировка без времени расчёта — для сравнения.
pub fn plain(q: &Quote) -> Value {
    let mut v = serde_json::to_value(q).unwrap();
    v.as_object_mut().unwrap().remove("at");
    v
}

/// Итог sell_after или его ошибка — без времени.
pub fn seen(r: &Result<Quote, Fail>) -> Result<Value, Fail> {
    r.as_ref().map(plain).map_err(Clone::clone)
}
