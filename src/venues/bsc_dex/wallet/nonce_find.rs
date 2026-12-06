//! Файл: venues/bsc_dex/wallet/nonce_find.rs
//! Что делает: решение 497 (W2, spec-Q §2.19; Р16.2) — транзакция, занявшая nonce кошелька, когда её хеша нет среди
//! наших (не записан или чужой): только узел, без старого состояния где можно.
//! 1. Блок, где nonce занят впервые: поиск по eth_getTransactionCount(кошелёк, блок) — сначала «галопом» от головы
//!    назад (голова − 1, − 2, − 4, …) до блока, где nonce ещё свободен, затем двоичный поиск между ними (≈ 2·log₂
//!    глубины запросов; нижняя граница не нужна). Узел не отдал состояние блока (у неархивного узла его держит только
//!    последние блоки) — запасной путь: тела блоков вперёд от блока отправки исходной (строка попыток first_block) до
//!    головы, по одному eth_getBlockByNumber(блок, true) на блок с темпом bsc.receipts_node_rps (существующий предел
//!    вызовов узла); блока отправки нет — человек.
//! 2. Тело блока eth_getBlockByNumber(блок, true): транзакция from == кошелёк и nonce == n — хеш, to, input.
//! 3. Вид: to == from и input пуст — пустая отмена (перевод себе: ничего не исполнено, монеты на месте; так подписывает
//!    отмену send/cancel.rs); иное — «другая транзакция» (разбор — по контексту операции, иначе человек).
//!
//! Кто вызывает: resolve_single.rs (nonce занят ни нашей транзакцией, ни отменой — Verdict::Odd).
//! От чего зависит: node/rpc.rs. Документация: execution-apis 16caee27 src/eth/state.yaml (eth_getTransactionCount с
//! номером блока), src/eth/block.yaml (eth_getBlockByNumber, полные транзакции).
//! Настройки: bsc.receipts_node_rps (темп запасного пути; не задана — запасного пути нет, человек).

use alloy_primitives::{Address, B256, Bytes, U64};
use serde::Deserialize;
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::rpc;

/// Поиск первого блока, где nonce занят: состояние «галоп» → «двоичный».
#[derive(Debug, Clone)]
pub struct Search {
    head: u64,
    /// Наименьший известный блок, где занят.
    taken: u64,
    /// Наибольший известный блок, где свободен (None — ещё не найден).
    free: Option<u64>,
    step: u64,
}

impl Search {
    /// Поиск от головы (на голове nonce занят). Ошибок нет.
    pub fn new(head: u64) -> Self {
        Self {
            head,
            taken: head,
            free: None,
            step: 1,
        }
    }

    /// Какой блок спросить следующим; None — ответ готов (first). Ошибок нет.
    pub fn next(&self) -> Option<u64> {
        match self.free {
            None if self.taken == 0 => None,
            None => Some(self.head.saturating_sub(self.step).min(self.taken - 1)),
            Some(f) if self.taken - f > 1 => Some(f + (self.taken - f) / 2),
            Some(_) => None,
        }
    }

    /// Ответ узла по блоку: занят ли nonce. Ошибок нет.
    pub fn feed(&mut self, block: u64, taken: bool) {
        if taken {
            self.taken = self.taken.min(block);
            if self.free.is_none() {
                self.step = self.step.saturating_mul(2);
            }
        } else {
            self.free = Some(self.free.map_or(block, |f| f.max(block)));
        }
    }

    /// Первый блок, где nonce занят (когда next() = None). Ошибок нет.
    pub fn first(&self) -> u64 {
        self.taken
    }
}

/// Транзакция тела блока (нужные поля).
#[derive(Debug, Clone, Deserialize)]
pub struct BlockTx {
    pub hash: B256,
    pub from: Address,
    pub to: Option<Address>,
    pub nonce: U64,
    pub input: Bytes,
}

/// Вид найденной транзакции.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Перевод себе без данных — пустая отмена (ничего не исполнено).
    EmptyCancel,
    /// Иная транзакция (адрес, первые 4 байта input).
    Other(Option<Address>, Vec<u8>),
}

/// Вид транзакции (см. шапку, п. 3). Ошибок нет.
pub fn kind(tx: &BlockTx) -> Kind {
    if tx.to == Some(tx.from) && tx.input.is_empty() {
        Kind::EmptyCancel
    } else {
        Kind::Other(tx.to, tx.input.iter().take(4).copied().collect())
    }
}

/// Тело блока (полные транзакции).
#[derive(Deserialize)]
struct Block {
    transactions: Vec<BlockTx>,
}

/// Транзакция кошелька с nonce в теле блока. Ошибки: узел.
async fn in_block(ctx: &Ctx, b: u64, wallet: Address, n: u64) -> GatewayResult<Option<BlockTx>> {
    let body: Option<Block> = rpc::call(
        ctx,
        "eth_getBlockByNumber",
        json!([format!("{b:#x}"), true]),
    )
    .await?;
    Ok(body.and_then(|x| pick(x.transactions, wallet, n)))
}

/// Транзакция кошелька с nonce среди транзакций тела блока. Ошибок нет.
pub fn pick(txs: Vec<BlockTx>, wallet: Address, n: u64) -> Option<BlockTx> {
    txs.into_iter()
        .find(|t| t.from == wallet && t.nonce.to::<u64>() == n)
}

/// Что делает: запасной путь — тела блоков вперёд от `from` до головы с темпом bsc.receipts_node_rps. Принимает:
/// окружение, (от, голова), кошелёк, nonce. Возвращает: Some((блок, транзакция)) или None (не найдено, темп не задан).
/// Ошибки: узел.
async fn scan(
    ctx: &Ctx,
    (from, head): (u64, u64),
    wallet: Address,
    n: u64,
) -> GatewayResult<Option<(u64, BlockTx)>> {
    let Ok(rps) = ctx.settings.integer("bsc.receipts_node_rps", ctx.at()) else {
        return Ok(None);
    };
    let pause = std::time::Duration::from_millis(1000 / rps.max(1));
    for b in from..=head {
        if let Some(t) = in_block(ctx, b, wallet, n).await? {
            return Ok(Some((b, t)));
        }
        tokio::time::sleep(pause).await;
    }
    Ok(None)
}

/// Что делает: транзакция, занявшая nonce `n` кошелька (см. шапку). Принимает: окружение, кошелёк, nonce, голову,
/// блок отправки исходной (None — нет записи: без запасного пути). Возвращает: Some((блок, транзакция)); None — nonce
/// не занят, состояние недоступно и запасного пути нет, или транзакции не найдено. Ошибки: узел (связь, ответ).
pub async fn find(
    ctx: &Ctx,
    wallet: Address,
    n: u64,
    (head, first): (u64, Option<u64>),
) -> GatewayResult<Option<(u64, BlockTx)>> {
    let taken = |c: U64| c.to::<u64>() > n;
    let at_head: U64 = rpc::call(
        ctx,
        "eth_getTransactionCount",
        json!([wallet, format!("{head:#x}")]),
    )
    .await?;
    if !taken(at_head) {
        return Ok(None);
    }
    let mut s = Search::new(head);
    while let Some(b) = s.next() {
        match rpc::call::<U64>(
            ctx,
            "eth_getTransactionCount",
            json!([wallet, format!("{b:#x}")]),
        )
        .await
        {
            Ok(c) => s.feed(b, taken(c)),
            // Узел без состояния этого блока — запасной путь по телам блоков от блока отправки.
            Err(_) => {
                return match first {
                    Some(f) => scan(ctx, (f, head), wallet, n).await,
                    None => Ok(None),
                };
            }
        }
    }
    let b = s.first();
    Ok(in_block(ctx, b, wallet, n).await?.map(|t| (b, t)))
}

#[cfg(test)]
#[path = "nonce_find_tests.rs"]
mod tests;
