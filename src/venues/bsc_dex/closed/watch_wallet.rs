//! Файл: venues/bsc_dex/closed/watch_wallet.rs
//! Что делает: решение 670 — одна проверка невходов на кошелёк (зачем она — closed/watch.rs). На каждой голове:
//! - nonce кошелька — один запрос. Nonce невхода ещё свободен — войти в цепь он не мог, квитанцию не спрашиваем;
//! - nonce занят — квитанция один раз: вошёл или место заняла другая транзакция;
//! - окончательный блок — один запрос на голову на все кошельки, и только когда самому старому невходу пора быть окончательным. Блок
//!   невхода окончателен: nonce свободен — проверка кончена; занят — последний взгляд на квитанцию (перестройка могла сменить того, кто
//!   занял nonce, не меняя их числа), и тоже кончена.
//!
//! Запросы идут через PAUSE после головы: на самой голове собирается следующая попытка продажи. Ошибок нет: узел молчит — следующая голова.
//! Кто вызывает: closed/watch.rs. От чего зависит: node/{rpc, heads}.rs, send/receipt.rs, wallet/{closed_row, signer}.rs,
//! gateway/closed_sale.rs. Настройки: bsc.node_http_url (ключ общей памяти окончательного блока).
//!
//! finalized — https://github.com/ethereum/execution-apis src/schemas/block.yaml (BlockTag).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use alloy_primitives::{B256, U64};
use serde::Deserialize;
use serde_json::json;

use crate::gateway::closed_sale;

use super::super::ctx::Ctx;
use super::super::node::{heads::Heads, rpc};
use super::super::send::receipt;
use super::super::send::stats::Stats;
use super::super::wallet::closed_row::{self, Miss};
use super::super::wallet::{queue_ref::QueueRef, signer};
use super::watch;

/// Сколько ждать после головы.
const PAUSE: Duration = Duration::from_millis(500);
/// Окончательным блок становится не раньше, чем через столько блоков (у Ethereum — 64–96): до этого о нём не спрашиваем.
const FINAL: u64 = 32;

/// Кошелёк: окружение, счётчики, очередь и её ключ.
pub struct Wallet {
    pub ctx: Ctx,
    pub heads: Heads,
    pub stats: Stats,
    pub queue: QueueRef,
    pub key: String,
}

impl Wallet {
    /// Ключ проверки: кошелёк и его узел. Ошибок нет.
    fn id(&self) -> String {
        format!("{}|{}", self.key, self.ctx.text("bsc.node_http_url").unwrap_or_default())
    }
}

/// Невход и прочитана ли его квитанция с тех пор, как занят его nonce.
#[derive(Clone)]
struct Seen {
    miss: Miss,
    read: bool,
}

/// Невходы под проверкой по ключу id; ключ есть — задача идёт.
static ALL: LazyLock<Mutex<HashMap<String, Vec<Seen>>>> = LazyLock::new(Default::default);

fn all() -> MutexGuard<'static, HashMap<String, Vec<Seen>>> {
    ALL.lock().unwrap_or_else(|p| p.into_inner())
}

/// Добавляет невход; задачи у кошелька нет — запускает. Ошибок нет.
pub fn add(w: Wallet, miss: Miss) {
    let id = w.id();
    let first = {
        let mut m = all();
        let first = !m.contains_key(&id);
        let list = m.entry(id.clone()).or_default();
        if !list.iter().any(|s| s.miss.hash == miss.hash) {
            list.push(Seen { miss, read: false });
        }
        first
    };
    if first {
        tokio::spawn(run(w, id));
    }
}

/// Задача кошелька: пока есть невходы. Ошибок нет.
async fn run(w: Wallet, id: String) {
    let mut rx = w.heads.watch();
    loop {
        tokio::time::sleep(PAUSE).await;
        look(&w, &id).await;
        {
            let mut m = all();
            if m.get(&id).is_none_or(|l| l.is_empty()) {
                m.remove(&id);
                return;
            }
        }
        if rx.changed().await.is_err() {
            all().remove(&id);
            return;
        }
    }
}

/// Один взгляд (см. шапку). Ошибок нет.
async fn look(w: &Wallet, id: &str) {
    let list = all().get(id).cloned().unwrap_or_default();
    let (Some(old), Some(head)) = (list.iter().map(|s| s.miss.last).min(), w.heads.latest().map(|h| h.number)) else {
        return;
    };
    // Окончательный блок — ДО nonce и квитанции: иначе блок мог стать окончательным после пустого ответа.
    let last = if head >= old + FINAL { finalized(&w.ctx, head).await } else { None };
    let Ok(from) = signer::address(&w.ctx) else {
        return;
    };
    let Ok(count) = rpc::call::<U64>(&w.ctx, "eth_getTransactionCount", json!([from, "latest"])).await else {
        return;
    };
    let count = count.to::<u64>();
    for Seen { miss, read } in list {
        let (taken, end) = (count > miss.nonce, last.is_some_and(|n| n >= miss.last));
        if !taken {
            if end { gone(w, id, &miss) } else { mark(id, miss.hash, false) }
            continue;
        }
        if read && !end {
            continue;
        }
        match receipt::read(&w.ctx, miss.hash).await {
            Ok(Some(r)) => {
                // Продажа остаётся в памяти сделки: по ней выручку засчитает ядро.
                drop_one(w, id, miss.hash);
                watch::landed(&w.ctx, &w.stats, &w.queue, &miss, r).await;
            }
            Ok(None) if end => gone(w, id, &miss),
            Ok(None) => mark(id, miss.hash, true),
            Err(_) => {}
        }
    }
}

/// Войти уже не может.
fn gone(w: &Wallet, id: &str, miss: &Miss) {
    closed_sale::forget(&miss.deal, miss.hash);
    drop_one(w, id, miss.hash);
}

/// Снимает невход с проверки — в памяти и в строке кошелька.
fn drop_one(w: &Wallet, id: &str, hash: B256) {
    if let Some(l) = all().get_mut(id) {
        l.retain(|s| s.miss.hash != hash);
    }
    closed_row::forget(&w.ctx, &w.key, hash);
}

fn mark(id: &str, hash: B256, read: bool) {
    if let Some(s) = all().get_mut(id).and_then(|l| l.iter_mut().find(|s| s.miss.hash == hash)) {
        s.read = read;
    }
}

#[derive(Deserialize)]
struct Final {
    number: U64,
}

/// Окончательный блок на голове `head`: кошельки одного узла спрашивают его один раз. None — узел не ответил. Ошибок нет.
async fn finalized(ctx: &Ctx, head: u64) -> Option<u64> {
    static LAST: LazyLock<tokio::sync::Mutex<HashMap<String, (u64, u64)>>> = LazyLock::new(Default::default);
    let node = ctx.text("bsc.node_http_url").ok()?;
    let mut m = LAST.lock().await;
    if let Some((_, n)) = m.get(&node).filter(|(at, _)| *at >= head) {
        return Some(*n);
    }
    let b: Option<Final> = rpc::call(ctx, "eth_getBlockByNumber", json!(["finalized", false])).await.ok()?;
    let n = b?.number.to();
    m.insert(node, (head, n));
    Some(n)
}
