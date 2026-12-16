//! Файл: venues/bsc_dex/check/quoter_fee_batch.rs
//! Что делает: решение 560, условия (а)–(в) правила — доказательство комиссии простой пары V2 по ответам роутера на
//! ОДНОМ блоке H.
//! Один пакет JSON-RPC (node/call.rs independent): pair.getReserves() и Router.getAmountsOut на каждый вход обеих
//! сторон. Запрос роутеру собирает та же функция, что у сверки (quote/quoter_calls.rs request: тот же адрес
//! dex.router, те же данные, тот же вид вызова {to, input} без отправителя — как quote/quoter.rs), разбор — та же
//! decode_input. Не через Multicall3: там отправителем роутеру был бы контракт Multicall3, а доказательство обязано
//! мерить тот же вызов, что сверка. Проверки по порядку (любая не прошла — «не доказано» с причиной): узел ответил на
//! пакет и на каждый вызов, ответы разбираются по ABI; резервы пары из пакета равны резервам свежей записи сверки;
//! ответ роутера на вход первой сверки равен ответу первой сверки (тот же вызов на том же блоке: не равны — состояние
//! под номером блока сменилось); пересечение отрезков даёт ровно одну комиссию в долях 1e-6 (check/v2_fee_proof.rs);
//! горячий путь — quote/pool_quote.rs swap по копии свежей записи с этой комиссией — равен ответу роутера на КАЖДОЙ
//! точке обеих сторон, до единицы. Узел только читается; в реестр здесь ничего не пишется. Входы приходят параметром
//! (Inputs — их собирает check/quoter_fee_sums.rs), отказ — Unproven (слова причины и текст узла).
//! Кто вызывает: check/quoter_fee.rs; тесты (tests/v2_fee_router_560/replay.rs — на записанных ответах узла).
//! От чего зависит: node/call.rs, quote/quoter_calls.rs, quote/pool_quote.rs, pools/abi_v2v3.rs (IV2Pair),
//! check/v2_fee_proof.rs.
//! Настройки: через quote/quoter_calls.rs — dex.router [DEX].
//!
//! Пакет запросов — JSON-RPC 2.0, раздел 6 «Batch»: https://www.jsonrpc.org/specification ; getAmountsOut —
//! UniswapV2Library.sol (ссылка — шапка math/v2.rs); eth_call(transaction, block) — execution-apis (ссылка — шапка
//! node/call.rs).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::PoolState;

use super::super::ctx::Ctx;
use super::super::node::call;
use super::super::pools::abi_v2v3::IV2Pair;
use super::super::pools::registry::Entry;
use super::super::quote::{pool_quote, quoter_calls};
use super::v2_fee_proof::{self, Point};

/// Причина: узел не ответил на пакет целиком.
pub const NO_BATCH: &str = "узел не ответил на пакет чтений";
/// Причина: запрос роутеру не собран (адрес роутера не читается).
pub const NO_REQUEST: &str = "запрос роутеру не собран";
/// Причина: пара не ответила на getReserves.
pub const NO_PAIR: &str = "пара не ответила на чтение резервов";
/// Причина: роутер не ответил на вызов одной из сумм (откат или ошибка узла на вызове).
pub const NO_ROUTER: &str = "роутер не ответил на одну из сумм";
/// Причина: ответ не разбирается по ABI.
pub const BAD_ABI: &str = "ответ роутера или пары не по ABI";
/// Причина: резервы пакета не те, с которыми шла сверка.
pub const RESERVES: &str = "резервы пары в пакете не равны резервам сверки на том же блоке";
/// Причина: ответ роутера на вход первой сверки в пакете другой.
pub const FIRST: &str = "ответ роутера на сумму сверки в пакете не равен ответу первой сверки";

/// Входы доказательства по сторонам (минимальные единицы токена входа стороны): по порядку набора, без повторов.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Inputs {
    pub buy: Vec<U256>,
    pub sell: Vec<U256>,
}

/// Не доказано: слова для причины паузы и текст узла (если он есть) — для одной строки журнала на вид причины.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unproven {
    pub why: String,
    pub node: Option<String>,
}

impl Unproven {
    /// Причина без текста узла. Ошибок нет.
    pub fn words(why: impl Into<String>) -> Self {
        let (why, node) = (why.into(), None);
        Self { why, node }
    }

    /// Причина с текстом узла. Ошибок нет.
    pub fn node(why: impl Into<String>, node: impl Into<String>) -> Self {
        let (why, node) = (why.into(), Some(node.into()));
        Self { why, node }
    }
}

/// Вход первой сверки стороны и ответ роутера на него (цифры паузы первой сверки).
#[derive(Debug, Clone, Copy)]
pub struct First {
    pub token_in: Address,
    pub amount: U256,
    pub remote: U256,
}

/// Байты ответа одного вызова пакета. Ошибки: слова `why` и текст узла (ответа нет — без текста).
fn piece(x: Option<Result<Bytes, String>>, why: &str) -> Result<Bytes, Unproven> {
    match x {
        Some(Ok(b)) => Ok(b),
        Some(Err(node)) => Err(Unproven::node(why, node)),
        None => Err(Unproven::words(why)),
    }
}

/// Доказательство комиссии пары на блоке (см. шапку). Принимает: окружение, свежую запись пары на блоке сверки, блок,
/// входы по сторонам, вход и ответ первой сверки. Возвращает: комиссию в долях 1e-6. Ошибки: «не доказано» — слова
/// причины и, если был, текст узла.
pub async fn prove(
    ctx: &Ctx,
    fresh: &Entry,
    block: u64,
    inputs: &Inputs,
    first: First,
) -> Result<u32, Unproven> {
    let PoolState::V2 { reserve0, reserve1 } = &fresh.pool.state else {
        return Err(Unproven::words(RESERVES));
    };
    let pair = fresh.pool.reference.address();
    let mut calls = vec![(pair, Bytes::from(IV2Pair::getReservesCall {}.abi_encode()))];
    // Вопросы роутеру: (покупка ли, токен входа, вход) — в порядке вызовов пакета.
    let mut asks: Vec<(bool, Address, U256)> = Vec::new();
    for (buy, token_in, list) in [
        (true, fresh.usdt, &inputs.buy),
        (false, fresh.coin, &inputs.sell),
    ] {
        for x in list {
            let ask = quoter_calls::request(ctx, fresh, token_in, *x)
                .map_err(|e| Unproven::node(NO_REQUEST, e.message))?;
            calls.push(ask);
            asks.push((buy, token_in, *x));
        }
    }
    let got = call::independent(ctx, &calls, &call::block_tag(block))
        .await
        .map_err(|e| Unproven::node(NO_BATCH, e.message))?;
    let mut answers = got.into_iter();
    let raw = piece(answers.next(), NO_PAIR)?;
    let rs = IV2Pair::getReservesCall::abi_decode_returns(&raw)
        .map_err(|e| Unproven::node(BAD_ABI, e.to_string()))?;
    if U256::from(rs.reserve0) != *reserve0 || U256::from(rs.reserve1) != *reserve1 {
        return Err(Unproven::words(RESERVES));
    }
    let (mut buys, mut sells, mut same) = (Vec::new(), Vec::new(), false);
    for (buy, token_in, x) in &asks {
        let raw = piece(answers.next(), NO_ROUTER)?;
        let o = quoter_calls::decode_input(fresh, &raw, *token_in, *x)
            .ok_or_else(|| Unproven::words(BAD_ABI))?;
        if *token_in == first.token_in && *x == first.amount {
            if o != first.remote {
                return Err(Unproven::words(FIRST));
            }
            same = true;
        }
        let (r_in, r_out) = if *token_in == fresh.pool.token0 {
            (*reserve0, *reserve1)
        } else {
            (*reserve1, *reserve0)
        };
        let point = Point {
            x: *x,
            o,
            r_in,
            r_out,
        };
        if *buy {
            buys.push(point);
        } else {
            sells.push(point);
        }
    }
    if !same {
        return Err(Unproven::words(FIRST));
    }
    let pips = v2_fee_proof::prove(&buys, &sells).map_err(Unproven::words)?;
    // Горячий путь: тот же расчёт, которым бот котирует пару, с найденной комиссией — на каждой точке.
    let mut cand = fresh.clone();
    cand.pool.fee_pips = Some(pips);
    for ((_, token_in, x), point) in asks.iter().zip(buys.iter().chain(&sells)) {
        let hot = pool_quote::swap(ctx, &cand, *token_in, true, *x);
        if !hot.is_ok_and(|s| s.complete && s.amount_out == point.o) {
            return Err(Unproven::words(v2_fee_proof::differs(pips)));
        }
    }
    Ok(pips)
}
