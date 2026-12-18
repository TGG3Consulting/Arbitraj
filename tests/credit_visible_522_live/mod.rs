//! Файл: tests/credit_visible_522_live/mod.rs
//! Что делает: решение 522 — стенд с читаемым балансом HTX для теста ожидания видимости депозита: живое ядро на SQLite
//! во временной папке и настоящий адаптер HTX, который ходит по HTTP в локальный сервер (как tests/t198_live: хранилище
//! открыто тестовым паролем, ключи htx заданы). Сервер (serve.rs): GET /v1/account/accounts/{id}/balance — записанный
//! ответ HTX 12.12.2026 (tests/data/mcrt_htx_2026-12-12/balance_70N.json; какой именно — ячейка стенда, тест
//! переключает её по времени живого случая); GET /v1/account/accounts — список из полей того же ответа (README данных);
//! прочее — 404. Запросы баланса пишутся в журнал стенда (время прихода).
//! Сделка MCRT (контракт BSC 0x4b8285ab433d8f69cb48d5ad62b415ed1a221e4f) на htx, ждёт доли: запись 37875.9717.
//! Кто вызывает: tests/credit_visible_522_mcrt.rs, tests/credit_visible_522_guard.rs.
//! От чего зависит: arb::core, arb::venues::htx, arb::settings, arb::storage, arb::gateway, arb::secrets.

#![allow(dead_code)]

mod coin;
mod serve;

pub use coin::{deal, index};

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arb::core::Core;
use arb::core::deal::Deal;
use arb::core::deps::Deps;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Стек потока теста (путь продажи глубокий — как tests/t198_live). Параметр теста, не настройка бота.
const STACK: usize = 16 * 1024 * 1024;

/// Ячейка стенда: номер записанного ответа баланса (700, 701, 702) и журнал запросов баланса.
#[derive(Clone, Default)]
pub struct Stand {
    pub balance: Arc<Mutex<u32>>,
    pub hits: Arc<Mutex<Vec<std::time::Instant>>>,
    /// Решение 522, тест «прибавка больше записи»: баланс mcrt trade вместо записанного (задаёт тест, как баланс
    /// ячейки tests/t198_live); None — записанное тело как есть.
    pub mcrt: Arc<Mutex<Option<String>>>,
}

/// Записанное тело ответа баланса номер `n`.
pub fn body(n: &u32) -> String {
    let p = format!(
        "{}/tests/data/mcrt_htx_2026-12-12/balance_{n}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(p).unwrap()
}

/// Число из строки.
pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Папка теста (новая).
pub fn dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("arb-522-{name}-{}", std::process::id()))
}

/// Тело теста в потоке со стеком STACK на своём однопоточном рантайме. Паника тела — паника теста.
pub fn big<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let run = move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(body);
    };
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

/// Ядро с адаптером HTX (ключи заданы) и ячейка стенда; ответ баланса — `n`; `extra` — настройки теста.
pub async fn start(d: &Path, n: u32, extra: Vec<(&str, Scope, Value)>) -> (Core, Stand) {
    let _ = std::fs::remove_dir_all(d);
    std::fs::create_dir_all(d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let stand = Stand::default();
    *stand.balance.lock().unwrap() = n;
    let url = serve::serve(stand.clone()).await;
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let pw = || Zeroizing::new("тест".to_string());
    vault.create(pw(), KDF).await.unwrap();
    for k in ["htx.api_key", "htx.api_secret"] {
        let v = Some(Zeroizing::new("k".to_string()));
        vault.change(pw(), k, v, KDF).await.unwrap();
    }
    let h = |k: &str, v: Value| (k.to_string(), Scope::Venue("htx".into()), v);
    let g = |k: &str, v: Value| (k.to_string(), Scope::Global, v);
    let mut list = vec![
        g("http.timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(10_000_000)),
        h("venue.rest_url", json!(url)),
        h("venue.quote_asset", json!("USDT")),
    ];
    list.extend(extra.into_iter().map(|(k, s, v)| (k.to_string(), s, v)));
    for (k, sc, v) in list {
        settings.set(&k, sc, Some(v), "тест").await.unwrap();
    }
    let ctx = arb::venues::htx::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: reqwest::Client::new(),
        journal: journal.clone(),
        raw: RawLog::start(d.join("raw"), settings.clone()),
    };
    let gw = Registry::new();
    gw.register(Arc::new(arb::venues::htx::Htx::new(ctx))).await;
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault,
        journal: journal.clone(),
    };
    let core = Core::start(Deps {
        gw,
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: d.to_path_buf(),
    })
    .await;
    index(&core);
    (core, stand)
}

/// Есть ли в журнале строка вида `kind` с текстом.
pub async fn logged(core: &Core, kind: &str, has: &str) -> bool {
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.iter()
        .any(|e| e.kind == kind && e.message.contains(has))
}

/// Есть ли в хронологии сделки строка с текстом.
pub fn noted(deal: &Deal, has: &str) -> bool {
    deal.timeline.iter().any(|(_, t)| t.contains(has))
}
