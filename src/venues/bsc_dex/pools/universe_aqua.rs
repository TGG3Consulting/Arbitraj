//! Файл: venues/bsc_dex/pools/universe_aqua.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы Aqua (aqua_swapvm, 1inch Aqua + SwapVM) во
//! вселенной. Пул Aqua — не контракт, а программа мейкера: запись реестра (dex.factory) Shipped(maker, app,
//! strategyHash, strategy) и валюты программы из Pushed(…, token, …) (1inch Aqua — events-and-interfaces, ссылка в
//! aqua.rs). Рынок ведёт их книгой aqua_book.rs (история — aqua_history.rs, только со встречным токеном подписки).
//! Вселенная за один проход волн:
//! 1. роли реестра и движка — Roles::checked (как у рынка: адреса и хеши кода из настроек DEX);
//! 2. история событий Shipped и Pushed реестра с блока развёртывания (deploy_block.rs AQUA) до головы кусками
//!    dex.logs_block_batch; разбор — Book::observe (тот же, что у рынка; Swapped движка не читается — валюты программы
//!    дают Pushed, а обменов в истории в сотни раз больше: запись first_run_dex_2026-11-26 aqua_ethereum_directory);
//! 3. открытые программы — aqua_attach::live (тот же rawBalances, что у рынка: валюта открыта при count 1..255, у
//!    программы ≥ 2 открытых валют) → СВОЯ книга вселенной (OWN, суд С-2г-1 Б1: книгу процесса рынка aqua_book.rs
//!    вселенная не трогает); проверка и котировка пула вселенной (aqua_directory::identity) берут программу из неё
//!    только в окружении вселенной (Ctx::universe, суд С-2г-2) и если книга рынка и dex.aqua_programs ребра не знают — кандидаты и решения рынка от вселенной не зависят;
//! 4. пулы вселенной — каждая пара открытых валют программы, оба направления платежа (`first`): id ребра —
//!    aqua::edge (тот же, что у кандидатов рынка aqua_directory::scan), ссылка — синглтон (движок, id); без предотбора
//!    (у программы нет своего адреса с балансами — universe_state.rs Direct).
//!
//! Книга вселенной — в памяти: после перезапуска её заполняет этот же проход (служба начинает с прохода волн).
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: ctx.rs, node/rpc.rs, quote/white_state.rs, pools/{aqua, aqua_book, aqua_attach, deploy_block, scan,
//! families, universe_store}.rs.
//! Настройки: dex.factory, dex.quoter, dex.factory_runtime_hash, dex.quoter_runtime_hash [DEX aqua_swapvm];
//! dex.logs_block_batch [bsc_dex].

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, RwLock};

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256};
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::quote::white_state;
use super::aqua::{self, IAqua, Roles};
use super::aqua_book::{Book, Offer};
use super::families::Family;
use super::universe_store::{SRC_ENUM, UniPool};

/// Пулы вселенной открытых программ `book` (чистая функция): каждая пара валют, оба `first`. Принимает: id DEX, движок,
/// книгу, блок. Ошибок нет.
pub(super) fn rows(family: &str, engine: Address, book: &Book, block: u64) -> Vec<UniPool> {
    let mut out = Vec::new();
    for h in book.hashes() {
        let assets: Vec<Address> = book.assets(h).map(|a| a.iter().copied().collect()).unwrap_or_default();
        out.extend(pairs(family, engine, h, &assets, block));
    }
    out
}

/// Пулы одной программы `h` с валютами `assets` (чистая функция): каждая пара (меньший, больший адрес), оба `first`.
/// Ошибок нет.
pub fn pairs(family: &str, engine: Address, h: B256, assets: &[Address], block: u64) -> Vec<UniPool> {
    let mut t: Vec<Address> = assets.iter().copied().filter(|a| !a.is_zero()).collect();
    t.sort();
    t.dedup();
    let mut out = Vec::new();
    for (i, a) in t.iter().enumerate() {
        for b in &t[i + 1..] {
            for first in [false, true] {
                out.push(UniPool {
                    family: family.to_string(),
                    address: engine,
                    token0: *a,
                    token1: *b,
                    source: SRC_ENUM.into(),
                    block,
                    live: true,
                    id: Some(aqua::edge(h, (*a, *b), first)),
                    multi: false,
                    cand: None,
                });
            }
        }
    }
    out
}

/// Проход по виду `f` (см. шапку). Возвращает: пулы открытых программ. Ошибки: настройки DEX, узел, роли не
/// подтверждены (aqua::bad).
pub async fn find(ctx: &Ctx, f: &'static Family) -> GatewayResult<Vec<UniPool>> {
    let chain = ctx.chain_id().ok_or_else(|| aqua::bad(ctx))?;
    let tip = white_state::head(ctx, "latest").await?;
    let roles = Roles::checked(ctx, f, &tip.selector()).await?;
    let start = super::deploy_block::get(ctx, f, roles.registry, super::deploy_block::AQUA).await?;
    let batch = super::scan::batch_size(ctx)?;
    let end_at = tip.number.to::<u64>();
    let topics = [IAqua::Shipped::SIGNATURE_HASH, IAqua::Pushed::SIGNATURE_HASH];
    let mut book = Book::default();
    let mut s = start;
    while s <= end_at {
        let e = end_at.min(s.saturating_add(batch - 1));
        let filter = json!({"address": [roles.registry], "topics": [topics],
            "fromBlock": format!("{s:#x}"), "toBlock": format!("{e:#x}")});
        let mut logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", json!([filter])).await?;
        logs.sort_by_key(|l| (l.block_number, l.log_index));
        for log in &logs {
            let _ = book.observe(roles, log);
        }
        s = e + 1;
    }
    let jobs: BTreeSet<(B256, Address)> = book
        .hashes()
        .flat_map(|h| book.assets(h).into_iter().flatten().map(move |t| (h, *t)))
        .collect();
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    let active = super::aqua_attach::live(ctx, roles, &book, jobs, &tip.selector()).await?;
    let out = rows(f.id, roles.engine, &active, end_at);
    keep(chain, roles, active);
    Ok(out)
}

/// Книга вселенной пространства (chain, роли) — заменяется целиком. Ошибок нет.
fn keep(chain: u64, roles: Roles, book: Book) {
    OWN.write().unwrap_or_else(|e| e.into_inner()).insert((chain, roles.registry, roles.engine), Arc::new(book));
}

/// Книга вселенной (суд С-2г-1 Б1): своя карта, не книга процесса рынка aqua_book.rs — рынок её не читает и в неё не
/// пишет; заменяется целиком каждым проходом (без слияния и без копии книги рынка).
type Books = HashMap<(u64, Address, Address), Arc<Book>>;
static OWN: LazyLock<RwLock<Books>> = LazyLock::new(Default::default);

/// Программа ребра `id` пары `pair` из книги вселенной (для проверки и котировки пулов вселенной —
/// aqua_directory::identity спрашивает её, только если ни книга рынка, ни dex.aqua_programs ребра не знают). Ошибок нет.
pub(super) fn offer(chain: u64, roles: Roles, id: B256, pair: (Address, Address)) -> Option<Offer> {
    let g = OWN.read().unwrap_or_else(|e| e.into_inner());
    g.get(&(chain, roles.registry, roles.engine))?.offer(id, pair)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::sol_types::SolValue;
    use std::io::Read;

    /// Суд С-2г-1 Б1, на записи aqua_ethereum_directory (first_run_dex_2026-11-26): программа, найденная вселенной,
    /// ложится в СВОЮ книгу — книга процесса рынка (aqua_book::current) её не получает, а проверка пула вселенной
    /// (offer) её находит.
    #[test]
    fn universe_book_does_not_touch_market_book() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/first_run_dex_2026-11-26/aqua_ethereum_directory.json.gz");
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
        let d: serde_json::Value = serde_json::from_str(&text).unwrap();
        let a = &d["active"][0];
        let p = super::aqua::Program {
            maker: a["maker"].as_str().unwrap().parse().unwrap(),
            traits: a["traits"].as_str().unwrap().parse().unwrap(),
            data: a["data"].as_str().unwrap().parse().unwrap(),
        };
        let h: B256 = a["order"].as_str().unwrap().parse().unwrap();
        let assets: Vec<Address> = a["assets"].as_object().unwrap().keys().map(|k| k.parse().unwrap()).collect();
        let mut book = Book::default();
        assert!(book.insert(p.maker, h, p.abi_encode().into()), "прообраз записи сходится с хешем программы");
        assert!(book.tokens(p.maker, h, &assets));
        let roles = Roles { registry: d["registry"].as_str().unwrap().parse().unwrap(), engine: d["app"].as_str().unwrap().parse().unwrap() };
        // Пространство книги — своё у теста (другие тесты процесса публикуют в книгу рынка сети 1).
        let chain = u64::from_be_bytes(*b"dexdex2d");
        let before = super::super::aqua_book::current(chain, roles).hashes().count();
        keep(chain, roles, book);
        let (x, y) = super::super::discover::sorted(assets[0], assets[1]);
        let market = super::super::aqua_book::current(chain, roles);
        assert_eq!((market.hashes().count(), market.pairs((x, y)).count()), (before, 0), "книга рынка не изменилась");
        let id = super::aqua::edge(h, (x, y), false);
        assert!(offer(chain, roles, id, (x, y)).is_some_and(|o| o.hash == h), "проверка пула вселенной находит программу");
        // Суд С-2г-2: без признака «пул вселенной» (окружение рынка) ребро, известное лишь книге вселенной, — отказ.
        let none = Book::default();
        assert!(super::super::aqua_directory::lookup(chain, roles, id, (x, y), &none, false).is_none(), "пул рынка — отказ");
        let uni = super::super::aqua_directory::lookup(chain, roles, id, (x, y), &none, true);
        assert!(uni.is_some_and(|o| o.hash == h), "пул вселенной — программа из книги вселенной");
    }
}
