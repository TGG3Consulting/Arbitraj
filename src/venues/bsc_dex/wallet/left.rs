//! Файл: venues/bsc_dex/wallet/left.rs
//! Что делает: решение 770, П7.3, часть 3 — уходил ли токен с кошелька после записи обмена и может ли обмен ещё войти (Venue::left_wallet). Только чтение, по нажатию человека и перед новым обменом
//! после его ответа «обмена не было»; на пути сделки не зовётся.
//! - Границу снизу ищут по времени блоков: двоичным поиском, не раньше блока после прошлого обмена этих денег. Часы компьютера и узла расходятся — запас назад равен нынешнему расхождению с головой.
//! - Уходы — события Transfer токена с кошелька: нулевые и самому себе пропускаются (events_log.rs parse): `transferFrom(кошелёк, …, 0)` может вызвать кто угодно.
//! - Ждать нечего: nonce обмена занят на глубине send.replaced_confirm_blocks или невход закрытой транзакции доказан (closed/late.rs). Хеш и nonce неизвестны — у узла нет отправленных и не вошедших
//!   транзакций кошелька («pending» равно «latest»).
//! - «Ещё может войти» важнее всего остального: узел старых блоков не помнит, а обмен в пути — ответ о пути, не «доказать нечем» (left).
//! - Запрос сам переходит на резервный узел, а тот мог отстать: голову берут той же пачкой, что и счёт транзакций, и логи; у логов она ниже — спросить позже.
//! - Узел отвечает на логи головы, а на нужные блоки — нет, или самих блоков у него нет: старых он не хранит, доказать нечем (NotApplicable). Иначе сбой — ошибка: спросить позже.
//!
//! Кто вызывает: venue.rs (left_wallet). От чего зависит: node/{rpc, call, heads}.rs, wallet/{events_log, signer}.rs, closed/late.rs, tokens.rs, num.rs.
//! Настройки: feed.stale_after_ms (свежесть головы), send.replaced_confirm_blocks.
//!
//! eth_getLogs, eth_getBlockByNumber, eth_getTransactionByHash, eth_getTransactionCount(«latest», «pending», номер) — https://github.com/ethereum/execution-apis (src/eth).

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256, U64, U256};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::left_wallet::{Left, LeftAsk, LeftWallet};

use super::super::node::{abi::IERC20, call::block_tag, jsonrpc, rpc};
use super::super::parts::Parts;
use super::super::{ctx::Ctx, num};
use super::{events_log, signer};

#[derive(Deserialize)]
struct Time {
    timestamp: U64,
}

#[derive(Deserialize)]
struct Sender {
    from: Address,
    nonce: U64,
}

/// Время блока, секунды Unix. None — у узла такого блока нет. Ошибки: узел.
async fn time(ctx: &Ctx, block: u64) -> GatewayResult<Option<i64>> {
    let b: Option<Time> = rpc::call(ctx, "eth_getBlockByNumber", json!([block_tag(block), false])).await?;
    Ok(b.and_then(|b| i64::try_from(b.timestamp.to::<u64>()).ok()))
}

/// Старых блоков узел не хранит: доказать нечем.
fn forgotten(ctx: &Ctx, block: u64) -> crate::gateway::errors::GatewayError {
    ctx.err(ErrorCode::NotApplicable, format!("узел не хранит блоки от {block} — уходил ли токен с кошелька, не узнать"))
}

/// Последний блок не новее `when` (секунды Unix), но не раньше `low`. Ошибки: узел; NotApplicable — нужных блоков у него нет.
async fn block_before(ctx: &Ctx, (head, now): (u64, i64), when: i64, low: u64) -> GatewayResult<u64> {
    if now <= when || head <= low {
        return Ok(head.max(low));
    }
    // Назад — удвоением шага: сколько блоков в секунде, у сетей разное.
    let (mut new, mut step) = (head, 1u64);
    let mut old = loop {
        let n = head.saturating_sub(step).max(low);
        match time(ctx, n).await? {
            Some(t) if t <= when => break n,
            Some(_) if n == low => return Ok(low),
            Some(_) => (new, step) = (n, step.saturating_mul(2)),
            None => return Err(forgotten(ctx, n)),
        }
    };
    while new - old > 1 {
        let n = old + (new - old) / 2;
        match time(ctx, n).await? {
            Some(t) if t <= when => old = n,
            Some(_) => new = n,
            None => return Err(forgotten(ctx, n)),
        }
    }
    Ok(old)
}

/// Разбор ответа пачки. Ошибки: узел.
fn read<T: serde::de::DeserializeOwned>(ctx: &Ctx, raw: Option<GatewayResult<Box<serde_json::value::RawValue>>>) -> GatewayResult<T> {
    let raw = raw.ok_or_else(|| ctx.err(ErrorCode::BadResponse, "неполный ответ пачки"))??;
    jsonrpc::decode(&raw, rpc::SOURCE).map_err(|e| ctx.tag(e))
}

/// Логи Transfer токена с кошелька от блока до головы. Голова — первым запросом той же пачки: отвечает один узел, и логи — не раньше неё. Ниже `seen` — узел отстал от того, который смотрели раньше.
/// Ошибки: узел; StaleData — узел отстал.
async fn logs(ctx: &Ctx, token: Address, wallet: Address, from: u64, seen: u64) -> GatewayResult<Vec<Log>> {
    let topics = json!([IERC20::Transfer::SIGNATURE_HASH, B256::left_padding_from(wallet.as_slice())]);
    let f = json!([{ "fromBlock": block_tag(from), "toBlock": "latest", "address": token, "topics": topics }]);
    let mut all = rpc::batch(ctx, &[("eth_blockNumber", json!([])), ("eth_getLogs", f)]).await?.into_iter();
    behind(ctx, read::<U64>(ctx, all.next())?.to(), seen)?;
    read(ctx, all.next())
}

/// Ошибки: StaleData — голова узла ниже `seen`.
fn behind(ctx: &Ctx, head: u64, seen: u64) -> GatewayResult<()> {
    if head >= seen {
        return Ok(());
    }
    Err(ctx.err(ErrorCode::StaleData, format!("узел отстал: его голова {head}, а смотрели уже {seen} — спросим позже")))
}

/// Почему обмен ещё может войти (None — не войдёт) и какую голову узел, отвечающий о логах, обязан уже знать. Хеша нет — голова последним запросом той же пачки: счёт транзакций не новее неё; есть — блок, на котором смотрели nonce. Ошибки: узел, StaleData, NotConfigured.
async fn open(p: &Parts, wallet: Address, head: u64, tx: Option<(B256, u64)>) -> GatewayResult<(Option<String>, u64)> {
    let ctx = &p.ctx;
    let count = |tag: &str| ("eth_getTransactionCount", json!([wallet, tag]));
    let Some((hash, nonce)) = tx else {
        let mut all = rpc::batch(ctx, &[count("latest"), count("pending"), ("eth_blockNumber", json!([]))]).await?.into_iter();
        let mut next = || read::<U64>(ctx, all.next()).map(|n| n.to::<u64>());
        let (latest, pending, seen) = (next()?, next()?, next()?);
        let why = (pending != latest).then(|| format!("у кошелька есть отправленные транзакции, которые ещё не вошли: {}", pending.saturating_sub(latest)));
        return Ok((why, seen));
    };
    let deep = head.saturating_sub(ctx.int("send.replaced_confirm_blocks")?);
    let (method, at) = count(&block_tag(deep));
    if rpc::call::<U64>(ctx, method, at).await?.to::<u64>() > nonce || super::super::closed::late::missed(p, wallet, (nonce, hash)).await? {
        return Ok((None, deep));
    }
    Ok((Some(format!("транзакция {hash} не вошла, но её место (nonce {nonce}) ещё свободно или занято только что")), deep))
}

/// Что делает: см. шапку. Принимает: окружение, токен, что известно об обмене. Ошибки: узел, StaleData, ключ — спросить позже; NotApplicable — старых блоков узел не хранит, а войти обмен уже не может.
pub async fn left(p: &Parts, token: Address, ask: &LeftAsk) -> GatewayResult<LeftWallet> {
    let ctx = &p.ctx;
    let wallet = signer::address(ctx)?;
    let bad = |what: &str| ctx.err(ErrorCode::BadResponse, what.to_string());
    let tx = match &ask.tx {
        Some((hash, nonce)) => Some((hash.parse::<B256>().map_err(|_| bad("хеш обмена не разобрать"))?, *nonce)),
        None => None,
    };
    // Может ли войти — раньше логов, а голову для логов спрашивают у узла после: вошедшую между чтениями логи уже покажут. Опрос голов мог отстать, он здесь — только свежесть узла.
    let head = p.heads.fresh(ctx)?.number;
    // Не узнали — спросить позже, каким бы кодом узел ни ответил: «решает человек» — только когда ждать нечего.
    let (open, seen) = open(p, wallet, head, tx).await.map_err(|e| if e.code == ErrorCode::NotApplicable { bad(&e.message) } else { e })?;
    match gone(p, token, wallet, ask, (tx, seen)).await {
        Ok(gone) => Ok(LeftWallet { gone, open }),
        Err(e) if e.code == ErrorCode::NotApplicable && open.is_some() => Ok(LeftWallet { gone: vec![], open }),
        Err(e) => Err(e),
    }
}

/// Уходы токена с кошелька после записи обмена, по порядку блоков. Ошибки: как у left.
async fn gone(p: &Parts, token: Address, wallet: Address, ask: &LeftAsk, (tx, seen): (Option<(B256, u64)>, u64)) -> GatewayResult<Vec<Left>> {
    let ctx = &p.ctx;
    let bad = |what: &str| ctx.err(ErrorCode::BadResponse, what.to_string());
    let dec = p.tokens.decimals(ctx, token).await?;
    let head: u64 = rpc::call::<U64>(ctx, "eth_blockNumber", json!([])).await?.to();
    behind(ctx, head, seen)?;
    let now = time(ctx, head).await?.ok_or_else(|| bad("узел не знает свою голову"))?;
    let skew = (Utc::now().timestamp() - now).abs();
    let low = ask.after.map_or(0, |b| b + 1);
    if low > head {
        return Err(ctx.err(ErrorCode::StaleData, format!("голова узла {head} не выше блока прошлого обмена — ждём следующий блок")));
    }
    let from = block_before(ctx, (head, now), ask.since.timestamp() - skew, low).await?;
    let all = match logs(ctx, token, wallet, from, seen).await {
        Ok(all) => all,
        Err(e) if e.code == ErrorCode::StaleData => return Err(e),
        Err(_) if logs(ctx, token, wallet, head, seen).await.is_ok() => logs(ctx, token, wallet, from, seen).await.map_err(|e| if e.code == ErrorCode::StaleData { e } else { forgotten(ctx, from) })?,
        Err(e) => return Err(e),
    };
    let give = num::to_units(ask.give, dec);
    let mut gone: Vec<Left> = vec![];
    let mut units: Vec<U256> = vec![];
    for log in &all {
        let Some(m) = events_log::parse(log, wallet).map_err(|e| bad(&e))?.filter(|m| !m.inbound && !m.removed && m.token == token) else { continue };
        let sum = num::to_decimal(m.units, dec).ok_or_else(|| bad("сумма Transfer не число"))?;
        let hash = m.tx.to_string();
        if let Some(i) = gone.iter().position(|x| x.tx == hash) {
            (gone[i].sum, units[i]) = (gone[i].sum + sum, units[i].saturating_add(m.units));
            continue;
        }
        let same_nonce = match tx {
            Some((own, nonce)) if own != m.tx => {
                let t: Option<Sender> = rpc::call(ctx, "eth_getTransactionByHash", json!([m.tx])).await?;
                // С кошелька токен мог увести и чужой вызов (transferFrom по разрешению): его nonce — не наш.
                t.is_some_and(|t| t.from == wallet && t.nonce.to::<u64>() == nonce)
            }
            _ => false,
        };
        let at = time(ctx, m.block).await?.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0));
        gone.push(Left { tx: hash, sum, at, block: m.block, same_nonce, whole: false });
        units.push(m.units);
    }
    for (x, units) in gone.iter_mut().zip(units) {
        x.whole = Some(units) == give;
    }
    Ok(gone)
}
