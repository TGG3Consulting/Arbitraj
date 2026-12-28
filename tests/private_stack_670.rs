//! Файл: tests/private_stack_670.rs
//! Что проверяет: решение 670 — закрытая продажа десятки раз возвращается ядру, а под ядром — настоящий закрытый путь адаптера (повтор
//! closed/sale.rs, выбор строителей, подпись, бандл, слежение, разбор исхода) на сцене private_buy_common: рабочий поток tokio не
//! переполняется (стек — stack_depth.rs WORKER: в сборке бота 2 МиБ), глубина ядра с адаптером — числом (решение 671). То же на условной
//! площадке и по каждому правилу — src/core/closed_stack_tests.rs, все пути продажи ядра — src/core/sale_depth_tests.rs.
//! Не входит: сборка обмена по маршруту (exec/trade.rs → исполнитель, перечтение пулов, проба). Данные обмена условные, как в других
//! тестах закрытой отправки: сцены с пулами Ethereum, исполнителем и ядром сразу в репозитории нет.
//! Кто вызывает: cargo test; сборка бота — linux.yml. От чего зависит: tests/{private_buy_common, private_sell_common}, arb::core,
//! src/core/stack_depth.rs. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;
#[path = "../src/core/stack_depth.rs"]
mod stack_depth;

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::deps::Deps;
use arb::core::types::*;
use arb::core::{closed_next, ledger};
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::{db::Db, journal::Journal};
use arb::venues::bsc_dex::closed::sale;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{Fate, builders_on, set};
use private_sell_common::attempt;

/// Сколько раз подряд продажа возвращается ядру.
const N: usize = 20;

/// Котировка и баланс условные, продажа — закрытый путь адаптера.
struct Dex {
    env: Env,
    nonces: Nonces,
    tag: AtomicU8,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "сцена: не используется"))
}

struct Seat(Arc<Dex>);

#[async_trait::async_trait]
impl Venue for Seat {
    fn id(&self) -> VenueId {
        self.0.env.ctx.venue()
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Dex
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(Seat(self.0.clone())))
    }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        Ok(Quote {
            venue: self.id(),
            asset: a.asset().clone(),
            side,
            qty,
            fillable_qty: qty,
            avg_price: Decimal::ONE,
            costs: Vec::new(),
            route: None,
            signal_route: None,
            pick: None,
            at: chrono::Utc::now(),
            cash: arb::core::types::Cash::Base,
            raw: None,
        })
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        stack_depth::spot("ордер");
        let d = &self.0;
        let once = |req: TradeRequest| attempt(&d.env, &d.nonces, req, d.tag.fetch_add(1, Ordering::SeqCst));
        sale::repeat(&d.env, req, once).await
    }
    /// Судьбу обмена сцена меняет своей задачей: успеет, пока попытка уже ждёт выяснения, — ядро спросит прежнюю попытку. Ответ
    /// сцены — исполнена целиком (раньше «не используется», и сделка вставала: сборки 51819294060 и 51990662608).
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        _: &arb::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        Ok(Some(TradeResult {
            filled_qty: req.qty,
            avg_price: req.worst_price.get(),
            request: req,
            status: TradeStatus::Filled,
            fees: Vec::new(),
            venue_ref: "0x01".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        }))
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        unused()
    }
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(Some(Balance { venue: self.id(), asset: asset.into(), free: Decimal::from(1_000), locked: Decimal::ZERO }))
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> {
        unused()
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        unused()
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        unused()
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        unused()
    }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> {
        unused()
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        unused()
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        unused()
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        unused()
    }
}

async fn core(tag: &str) -> Core {
    let d = std::env::temp_dir().join(format!("arb-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let changes = broadcast::channel(64).0;
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let notifier = Notifier { http: reqwest::Client::new(), settings: settings.clone(), vault, journal: journal.clone() };
    Core::start(Deps { gw: Registry::new(), settings, journal, notifier, db, changes, buffer: 64, data_dir: d }).await
}

/// Сделка записи (tests/data/restart_filled_2026-12-04) перед продажей на площадке сцены.
fn deal(at: &VenueId, tag: &str) -> Deal {
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut v: Value = serde_json::from_str(&raw).unwrap();
    v["plan_profit_usd"] = json!("0");
    let mut d: Deal = serde_json::from_value(v).unwrap();
    (d.id, d.at, d.step) = (format!("д670-{tag}"), at.clone(), Step::Selling);
    d.direction.sell_on = at.clone();
    d.dex_account = Some(DexAccountId("w1".into()));
    (d.qty, d.proceeds) = (Decimal::from(1_000), Decimal::ZERO);
    d.sells.clear();
    d
}

/// `first` — метка первой попытки: данные обмена тестов одного процесса не совпадают.
async fn body(tag: &str, first: u8) {
    let (w, env, nonces) = builders_on(tag).await;
    let at = env.ctx.venue();
    set(&env.ctx, "send.sell_misses_max", Scope::Venue(at.0.clone()), json!(1)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let core = core(tag).await;
    let dex = Dex { env, nonces, tag: AtomicU8::new(first) };
    core.inner.deps.gw.register(Arc::new(Seat(Arc::new(dex)))).await;
    let kinds = [(at.clone(), VenueKind::Dex), (VenueId("mexc".into()), VenueKind::Cex)];
    *core.inner.kinds.write().unwrap() = kinds.into_iter().collect();
    for (name, v) in [("venue.quote_asset", json!("USDT")), ("exec.dex_slippage_pct", json!("0.5"))] {
        core.inner.deps.settings.set(name, Scope::Venue(at.0.clone()), Some(v), "тест").await.unwrap();
    }
    for (name, n) in [("risk.outcome_poll_s", 1), ("risk.outcome_max_s", 30)] {
        core.inner.deps.settings.set(name, Scope::Global, Some(json!(n)), "тест").await.unwrap();
    }
    let d = deal(&at, tag);
    ledger::save(&core, &d).await;
    // Пять строителей на попытку; после N попыток следующая входит.
    let wire = w.clone();
    tokio::spawn(async move {
        while wire.posts.lock().unwrap().len() < 5 * N {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        *wire.fate.lock().unwrap() = Fate::Included;
    });
    let id = d.id.clone();
    let sale = tokio::spawn(closed_next::entry(&core, d));
    tokio::time::timeout(Duration::from_secs(120), sale).await.expect("цепочка кончилась").unwrap();
    let d = core.deals().into_iter().find(|d| d.id == id).unwrap();
    assert_eq!((d.sells.len(), d.qty), (1, Decimal::ZERO), "{:?}", d.timeline.last());
    assert!(w.posts.lock().unwrap().len() >= 5 * N);
}

#[test]
fn the_closed_adapter_under_the_core_fits_the_worker_stack() {
    stack_depth::on_worker(body("stack670", 0));
}

/// Глубина ядра с адаптером. Замер 25.12: 476 КиБ в сборке бота, из них адаптер 155.
#[test]
fn the_depth_of_the_closed_adapter_under_the_core() {
    let (depth, spots) = stack_depth::measure(|| body("depth670", 100));
    println!("ГЛУБИНА|закрытый адаптер под ядром|{depth}|{spots:?}|");
    let limit = stack_depth::LIMIT;
    assert!(depth <= limit, "продажа занимает {} КиБ стека, предел {} КиБ; места: {spots:?}", depth / 1024, limit / 1024);
}
