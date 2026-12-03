//! Файл: venues/bsc_dex/node/rpc_race.rs
//! Что делает: гонка одной пачки JSON-RPC на все узлы HTTP (основной и резервный bsc.node_http_url_backup) — решение 71:
//! повтор тяжёлого блока ленты квитанций, на котором стоит конвейер. Побеждает первый ответ, ПРОШЕДШИЙ проверку
//! вызывающего (для ленты — заголовок есть и квитанции полные), а не первый HTTP 200: отстающий узел может быстро
//! ответить null или неполными квитанциями.
//! Кто вызывает: node/receipts_io.rs (fetch_block); tests/bsc_dex_receipts_pipe.rs (first_accepted на записях).
//! От чего зависит: rpc_capped.rs (Capped, split), rpc.rs (status_ok, SOURCE), pace.rs, failover.rs, gateway/http.rs.
//! Настройки: bsc.node_http_url, bsc.node_http_url_backup — через failover.rs.

use serde_json::Value;
use serde_json::value::RawValue;

use crate::gateway::errors::GatewayResult;
use crate::gateway::http::{self, Fail, Limits};

use super::super::ctx::Ctx;
use super::super::errors;
use super::failover::Link;
use super::rpc::{SOURCE, status_ok};
use super::rpc_capped::{Capped, split_from};
use super::{jsonrpc, pace};

/// Чем кончилась гонка без принятого ответа: что ответил каждый узел.
#[derive(Default)]
pub struct Lost {
    /// Ответы пришли, но не прошли проверку вызывающего — причины всех узлов (null, неполные квитанции…) и голова
    /// каждого такого узла (если вызывающий её узнал).
    pub rejected: Vec<Reject>,
    /// Ошибка связи или узла (последняя); в коробке — итог гонки остаётся маленьким (clippy result_large_err).
    pub failed: Option<Box<crate::gateway::errors::GatewayError>>,
    /// Ответ больше предела (последний такой) — тоже в коробке, по той же причине.
    pub over: Option<Box<Fail>>,
}

/// Непринятый ответ узла: причина и голова этого узла (eth_blockNumber в той же пачке; None — не узнали).
#[derive(Debug, Clone)]
pub struct Reject {
    pub why: String,
    pub head: Option<u64>,
}

/// Та же пачка СРАЗУ на все узлы (основной и резервный bsc.node_http_url_backup) — первый ответ, ПРОШЕДШИЙ проверку
/// `accept` (решение 71: повтор тяжёлого блока ленты, на котором стоит конвейер). Отстающий узел может быстро ответить
/// null или неполными квитанциями — такой ответ не выигрывает, ждём остальных. Каждый запрос — в очереди узла со своим
/// весом. Принимает: вызовы, пределы, проверку итогов пачки. Возвращает: принятое; ни одного — Lost.
pub async fn batch_race<T>(
    ctx: &Ctx,
    calls: &[(&str, Value)],
    lim: Limits,
    accept: impl Fn(Vec<GatewayResult<Box<RawValue>>>) -> Result<T, Reject>,
) -> Result<T, Lost> {
    let urls = ctx.failover.urls(ctx, Link::Http).map_err(|e| Lost {
        failed: Some(Box::new(e)),
        ..Lost::default()
    })?;
    let body = Value::Array(
        calls
            .iter()
            .enumerate()
            .map(|(i, (m, p))| jsonrpc::request(i as u64, m, p))
            .collect(),
    );
    let runs: Vec<_> = urls
        .iter()
        .map(|(_, url)| {
            let body = &body;
            async move {
                let source = host_source(url.as_str());
                let res = pace::run(ctx, calls.len(), || one(ctx, url.as_str(), body, lim)).await;
                (source, res)
            }
        })
        .collect();
    // Этап 2 полного цикла: ответ каждого узла — в сырой журнал (node/rpc_rec.rs; соединение — хост узла).
    let rec = |source: &str, text: String| {
        super::rpc_rec::rec(ctx, source, std::borrow::Cow::Borrowed(&body), text)
    };
    first_accepted_from(runs, calls.len(), accept, rec).await
}

/// Первый ответ из `runs`, прошедший `accept` (без сети — проверяется на записанных ответах). Не прошёл, больше
/// предела, ошибка — ждём остальных. Принимает: запросы, число вызовов пачки, проверку. Возвращает: принятое или
/// Lost (что ответил каждый узел). Ошибок кроме Lost нет.
pub async fn first_accepted<T, F>(
    runs: Vec<F>,
    n: usize,
    accept: impl Fn(Vec<GatewayResult<Box<RawValue>>>) -> Result<T, Reject>,
) -> Result<T, Lost>
where
    F: std::future::Future<Output = GatewayResult<Capped<String>>>,
{
    let runs: Vec<_> = runs
        .into_iter()
        .map(|f| async move { (SOURCE.to_string(), f.await) })
        .collect();
    first_accepted_from(runs, n, accept, |_, _| {}).await
}

/// То же, у каждого запроса — свой источник ошибок (хост узла — host_source): ошибки вызовов внутри пачки называют
/// узел. Этап 2 полного цикла: `rec` получает каждый пришедший ответ (источник, текст владением) после разбора — для
/// сырого журнала (node/rpc_rec.rs), без копии тела. Принимает: запросы (источник, итог), число вызовов, проверку,
/// запись ответа. Возвращает: как first_accepted.
pub async fn first_accepted_from<T, F>(
    runs: Vec<F>,
    n: usize,
    accept: impl Fn(Vec<GatewayResult<Box<RawValue>>>) -> Result<T, Reject>,
    rec: impl Fn(&str, String),
) -> Result<T, Lost>
where
    F: std::future::Future<Output = (String, GatewayResult<Capped<String>>)>,
{
    let mut runs: futures_util::stream::FuturesUnordered<F> = runs.into_iter().collect();
    let mut lost = Lost::default();
    while let Some((source, res)) = futures_util::StreamExt::next(&mut runs).await {
        match res {
            Ok(Capped::Got(text)) => {
                let parts = split_from(&text, n, &source);
                rec(&source, text);
                match parts
                    .map_err(|e| Reject {
                        why: e.message,
                        head: None,
                    })
                    .and_then(&accept)
                {
                    Ok(t) => return Ok(t),
                    Err(why) => lost.rejected.push(why),
                }
            }
            Ok(Capped::Over(f)) => lost.over = Some(Box::new(f)),
            Err(e) => lost.failed = Some(Box::new(e)),
        }
    }
    if lost.over.is_none() && lost.failed.is_none() && lost.rejected.is_empty() {
        lost.failed = Some(Box::new(errors::bad("нет адреса узла", SOURCE, "")));
    }
    Err(lost)
}

/// Источник ошибок узла с его хостом — «узел BSC (HTTP) bsc-dataseed1.bnbchain.org»: только хост, без пути и
/// параметров (в них может быть ключ провайдера). Адрес не разбирается — без хоста. Ошибок нет.
pub fn host_source(url: &str) -> String {
    match reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
    {
        Some(h) => format!("{SOURCE} {h}"),
        None => SOURCE.to_string(),
    }
}

/// Один узел: обмен с пределами. Ошибки: связь, HTTP; превышение предела — Over.
pub(super) async fn one(
    ctx: &Ctx,
    url: &str,
    body: &Value,
    lim: Limits,
) -> GatewayResult<Capped<String>> {
    // Ошибка называет узел (только хост): 429 одного из публичных узлов ленты — видно, какого.
    exchange(ctx, url, body, lim, &host_source(url)).await
}
pub(super) async fn exchange(
    ctx: &Ctx,
    url: &str,
    body: &Value,
    lim: Limits,
    source: &str,
) -> GatewayResult<Capped<String>> {
    super::chain_seen::verify_http(ctx, url).await?;
    // Аудит settle-node п. 12: сбой обмена подтверждение сети не снимает (только ответ другой сети).
    match http::exchange(
        ctx.http
            .post(url)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .json(body),
        lim,
    )
    .await
    {
        Ok((status, text)) => status_ok(status, text, source).map(Capped::Got),
        Err(f @ (Fail::TooBig { .. } | Fail::Total { .. })) => Ok(Capped::Over(f)),
        Err(f) => Err(errors::from_fail(&f, &lim, source)),
    }
}
