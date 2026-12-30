//! Файл: venues/mexc/rest.rs
//! Что делает: запросы REST к MEXC — публичные и подписанные (HMAC SHA256), разбор ответа, перевод ошибок в коды
//! шлюза, переход на резервный адрес только при сбое сети. Ответы пишутся в сырой журнал (raw.*), кроме пути listenKey.
//! Кто вызывает: файлы адаптера MEXC.
//! От чего зависит: ctx.rs, errors.rs, reply.rs, gateway/http.rs, hmac, sha2, reqwest.
//! Настройки: venue.rest_url, venue.rest_fallback_url, venue.recv_window_ms, http.*; через ip_weight.rs —
//! venue.public_ip_weight_10s; через gateway/waf_block.rs — venue.rate_limit_pause_ms (решение 513); секреты mexc.api_key, mexc.api_secret.
//!
//! Подпись — по официальному разделу «Signature» https://www.mexc.com/api-docs/spot-v3/introduction:
//! «Signatures use the HMAC SHA256 algorithm», «totalParams = queryString + requestBody», «the parameter sequence used
//! when generating the signature must match the sequence actually sent», «lowercase hexadecimal only», заголовок ключа
//! `X-MEXC-APIKEY`. Все параметры (в том числе у POST/PUT/DELETE) отправляются в строке запроса — это разрешено
//! («parameters may be sent entirely in the Query String») и снимает вопрос Content-Type (application/x-www-form-urlencoded
//! даёт 700013). recvWindow — меньше 60000 (700005 «recvWindow must less than 60000»; решение 118, А-🟡1).
//! Разбор ответа и пауза по Retry-After — reply.rs. Большой ответ (signed_heavy) разбирается вне рабочих потоков.
//! Свой ограничитель веса публичных запросов (Тигран 09.11: согласовано) — ip_weight.rs (venue.public_ip_weight_10s).

use hmac::{Hmac, KeyInit, Mac};
use reqwest::Method;
use serde_json::Value;
use sha2::Sha256;

use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::reply;

/// Предел recvWindow — из официальной документации (код 700005 «recvWindow must less than 60000»): значение должно
/// быть строго меньше.
const MAX_RECV_WINDOW_MS: u64 = 60_000;

/// Параметры запроса: пары ключ — значение (порядок сохраняется — он же порядок подписи).
pub type Params = Vec<(&'static str, String)>;

/// Публичный GET (без подписи). Возвращает: ответ (поле data, если ответ в обёртке {code, data}).
/// Тигран 09.11 (согласовано): перед запросом — место в окне веса IP (ip_weight.rs: фон ждёт, путь сделки — нет).
/// Ошибки: как send; ip_weight::slot (вес пути не сверен — Internal; вес больше venue.public_ip_weight_10s — NotConfigured).
pub async fn public(ctx: &Ctx, path: &str, params: Params) -> GatewayResult<Value> {
    let query = query(&params)?;
    super::ip_weight::slot(ctx, path).await?;
    send(ctx, Method::GET, path, &query, None, Op::Other).await
}

/// Решение 392 (ревью t180, Н2): публичный GET, необязательный для сделки (ценовой коридор): место в окне веса IP —
/// без ожидания и без пропуска сверх бюджета (ip_weight::slot_optional). Ошибки: как public; RateLimited — места нет.
pub async fn public_optional(ctx: &Ctx, path: &str, params: Params) -> GatewayResult<Value> {
    let query = query(&params)?;
    super::ip_weight::slot_optional(ctx, path).await?;
    send(ctx, Method::GET, path, &query, None, Op::Other).await
}

/// Подписанный запрос. Принимает: метод, путь, параметры (без timestamp/recvWindow), вид операции.
/// Возвращает: ответ. Ошибки: SecretsLocked/NotConfigured (ключи), единые коды ошибок MEXC.
pub async fn signed(
    ctx: &Ctx,
    method: Method,
    path: &str,
    mut params: Params,
    op: Op,
) -> GatewayResult<Value> {
    let (key, secret) = ctx.keys()?;
    let recv = ctx.int("venue.recv_window_ms")?;
    if recv >= MAX_RECV_WINDOW_MS {
        return Err(ctx.tag(GatewayError::new(
            ErrorCode::NotConfigured,
            None,
            format!("venue.recv_window_ms = {recv}: у MEXC строго меньше {MAX_RECV_WINDOW_MS}"),
        )));
    }
    params.push(("recvWindow", recv.to_string()));
    params.push((
        "timestamp",
        chrono::Utc::now().timestamp_millis().to_string(),
    ));
    let canon = query(&params)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| {
        ctx.tag(GatewayError::new(
            ErrorCode::InvalidCredentials,
            None,
            "Пустой секретный ключ MEXC",
        ))
    })?;
    mac.update(canon.as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());
    let full = format!("{canon}&signature={signature}");
    send(ctx, method, path, &full, Some(key.as_str()), op).await
}

/// Подписанный запрос с большим ответом (решение 131: config/getall ~5.6 МБ): разбор JSON — в потоке блокирующих
/// задач (spawn_blocking), не в рабочем потоке tokio. Принимает и возвращает — как signed.
pub async fn signed_heavy(
    ctx: &Ctx,
    method: Method,
    path: &str,
    params: Params,
    op: Op,
) -> GatewayResult<Value> {
    HEAVY
        .scope(true, signed(ctx, method, path, params, op))
        .await
}

tokio::task_local! {
    /// Разбор ответа — вне рабочих потоков (signed_heavy).
    static HEAVY: bool;
}

/// Строка параметров «k=v&k=v» в порядке передачи (он же порядок подписи). Значения кодируются по правилам строки
/// запроса (запятые в списках — «URL-encode them when signing; encoding must use uppercase only»).
/// Ошибка Internal — в значении перевод строки (защита от подмены параметров).
fn query(params: &Params) -> GatewayResult<String> {
    let mut out = Vec::with_capacity(params.len());
    for (k, v) in params {
        if v.contains(['\r', '\n']) {
            return Err(GatewayError::new(
                ErrorCode::Internal,
                None,
                format!("Недопустимый символ в параметре {k}"),
            ));
        }
        out.push(format!("{k}={}", encode(v)));
    }
    Ok(out.join("&"))
}

/// Кодирование значения для строки запроса: буквы, цифры и «-_.~» как есть, остальное — %XX в верхнем регистре.
fn encode(v: &str) -> String {
    let mut s = String::with_capacity(v.len());
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Отправка с переходом на резервный адрес при сбое сети. key — заголовок X-MEXC-APIKEY (None — публичный запрос).
async fn send(
    ctx: &Ctx,
    m: Method,
    path: &str,
    query: &str,
    key: Option<&str>,
    op: Op,
) -> GatewayResult<Value> {
    let urls = ctx.rest_urls()?;
    let lim = ctx.limits()?;
    // Пауза по Retry-After после 418/429: запрос не отправляется вовсе (решение 118, А-🔴3).
    // Решение 201: ручная работа ждёт конец паузы (gateway/patience.rs), автоматика — отказ сразу.
    crate::gateway::patience::wait(reply::pause_left_ms()).await;
    reply::gate()?;
    let mut last = None;
    for base in &urls {
        let url = if query.is_empty() {
            format!("{base}{path}")
        } else {
            format!("{base}{path}?{query}")
        };
        let mut req = ctx.client()?.request(m.clone(), url);
        if let Some(key) = key {
            req = req.header("X-MEXC-APIKEY", key);
        }
        match crate::gateway::http::exchange_full(req, lim).await {
            Ok(r) => {
                let status = r.status.as_u16();
                // Решение 513: 403 WAF — общая пауза адаптера, журнал и уведомление; первый ответ не 403 — снятие.
                let waf = crate::gateway::waf_block::after_reply(
                    super::ctx::ID,
                    "MEXC",
                    path,
                    r.status.as_u16(),
                    &ctx.settings,
                    &ctx.journal,
                )
                .await;
                let parsed = if HEAVY.try_with(|h| *h).unwrap_or(false) {
                    let (c, p) = (ctx.clone(), path.to_string());
                    tokio::task::spawn_blocking(move || reply::parse(&c, &p, &r, op))
                        .await
                        .map_err(|e| {
                            GatewayError::new(
                                ErrorCode::Internal,
                                Some(ctx.venue()),
                                format!("разбор ответа {path} прерван: {e}"),
                            )
                        })?
                } else {
                    reply::parse(ctx, path, &r, op)
                };
                let parsed = parsed.map_err(|mut e| {
                    if let Some(n) = &waf {
                        e.message = format!("{} — {n}", e.message);
                    }
                    e
                });
                return parsed.map_err(|e| errors::unsure(e, op).answered(status));
            }
            // Резерв — только если запрос точно не дошёл; иначе ордер или вывод мог исполниться — не повторяем.
            Err(f) if may_fallback(&f, op) => last = Some(errors::from_fail(&f, &lim)),
            Err(f) => return Err(errors::fail_for(&f, &lim, op)),
        }
    }
    Err(last.unwrap_or_else(|| {
        GatewayError::new(
            ErrorCode::NotConfigured,
            Some(ctx.venue()),
            "Не задан адрес REST",
        )
    }))
}

/// Можно ли повторить запрос на резервном адресе: только если запрос точно не дошёл (соединение не установлено), а
/// срок без ответа — только для справочников (Op::Other). Принимает: сбой, операцию. Ошибок нет.
pub fn may_fallback(f: &crate::gateway::http::Fail, op: Op) -> bool {
    f.not_sent() || (op == Op::Other && f.is_timeout())
}
