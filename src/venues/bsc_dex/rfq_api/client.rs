//! HTTPS-клиент RFQ по API (решение 585 ч. 4). Базовый адрес — swaap.base_url / renegade.auth_url; ключ уходит
//! только на официальный адрес (рекомендация этой площадки в config/first_run.toml, как dexalot/client.rs trusted).
//! Без перенаправлений и повторов; 429/503 с Retry-After — пауза адреса (quote/rfq_feed.rs Endpoint).
//! Swaap (docs.swaap.xyz «RFQ API — Authentication»): заголовок x-api-key.
//! Renegade (rust-sdk renegade-fi b39982db, src/http.rs и src/auth.rs; docs.renegade.fi «Solver RFQ»): заголовки
//! X-Renegade-Api-Key, x-renegade-auth-expiration (мс эпохи), x-renegade-auth = base64 без выравнивания от
//! HMAC-SHA256 (ключ — base64-секрет 32 байта) над «путь?запрос» + заголовки x-renegade* (кроме x-renegade-auth) по
//! алфавиту «имя+значение» + тело. Срок подписи — renegade.quote_budget_ms (запрос дольше бюджета не ждётся).
//! Кто вызывает: rfq_api/swaap.rs, rfq_api/renegade.rs, rfq_api/check.rs.
//! От чего зависит: gateway/http.rs, quote/rfq_feed.rs, secrets (хранилище), settings/recommendations.rs.
//! Настройки: swaap.base_url, renegade.auth_url, renegade.quote_budget_ms; секреты swaap.api_key, renegade.api_key,
//! renegade.api_secret.
use super::{Kind, fail};
use crate::{
    gateway::{errors::GatewayResult, http},
    venues::bsc_dex::{ctx::Ctx, quote::rfq_feed::Endpoint},
};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use reqwest::{Client, Url, header::HeaderValue};
use serde_json::Value;
use sha2::Sha256;
use std::sync::OnceLock;

/// Что делает: имя настройки базового адреса источника.
fn base_key(k: Kind) -> &'static str {
    match k {
        Kind::Swaap => "swaap.base_url",
        Kind::Renegade => "renegade.auth_url",
    }
}

/// Что делает: один запрос. Принимает: источник, путь с запросом («/v1/rfq/quote»), тело (None — GET).
/// Возвращает: None — ответ 204 (у Renegade «котировки нет»), иначе JSON. Ошибки: адрес не официальный, ключа нет,
/// сеть, HTTP не 2xx (в тексте — только код и поле error).
pub(super) async fn call(ctx: &Ctx, k: Kind, path: &str, body: Option<&Value>) -> GatewayResult<Option<Value>> {
    let name = base_key(k);
    let base = ctx.text(name)?;
    let label = k.label();
    let root = Url::parse(base.trim_end_matches('/')).map_err(|_| fail(ctx, format!("{name}: некорректный URL")))?;
    if root.scheme() != "https" || root.host().is_none() || !root.username().is_empty() || root.password().is_some()
        || root.query().is_some() || root.fragment().is_some() || !trusted(name, ctx.place.id, &root)
    {
        return Err(fail(ctx, format!("{label}: {name} — только официальный HTTPS адрес из «Первого запуска»")));
    }
    let url = Url::parse(&format!("{}{path}", root.as_str().trim_end_matches('/')))
        .map_err(|_| fail(ctx, format!("{label}: некорректный путь API")))?;
    let endpoint = Endpoint::available(&root, ctx)
        .ok_or_else(|| fail(ctx, format!("{label}: недоступна сеть или действует Retry-After")))?;
    static CLIENT: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| Client::builder().redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never()).build())
        .as_ref()
        .map_err(|_| fail(ctx, format!("{label}: не удалось открыть HTTPS")))?;
    let bytes = body.map(|b| serde_json::to_vec(b).unwrap_or_default()).unwrap_or_default();
    let mut req = if body.is_some() {
        client.post(url.clone()).header("content-type", "application/json").body(bytes.clone())
    } else {
        client.get(url.clone())
    };
    for (h, v) in headers(ctx, k, &url, &bytes)? {
        let mut value = HeaderValue::from_str(&v).map_err(|_| fail(ctx, format!("{label}: неверный формат ключа API")))?;
        value.set_sensitive(true);
        req = req.header(h, value);
    }
    let reply = http::exchange_full(req, ctx.limits()?)
        .await
        .map_err(|_| fail(ctx, format!("{label}: полный ответ не получен")))?;
    let status = reply.status;
    endpoint.record(&reply);
    if status.as_u16() == 204 {
        return Ok(None);
    }
    let data: Value = serde_json::from_str(&reply.text)
        .map_err(|_| fail(ctx, format!("{label}: HTTP {}, ответ не JSON", status.as_u16())))?;
    if !status.is_success() || data.get("success") == Some(&Value::Bool(false)) {
        let why: String = data.get("error").and_then(Value::as_str).unwrap_or("запрос отклонён").chars().take(160).collect();
        return Err(fail(ctx, format!("{label}: HTTP {}, {why}", status.as_u16())));
    }
    Ok(Some(data))
}

/// Что делает: адрес совпадает с рекомендацией этой площадки (config/first_run.toml). Возвращает: да / нет.
fn trusted(name: &str, venue: &str, url: &Url) -> bool {
    crate::settings::recommendations::venue_value(name, venue)
        .and_then(|v| Url::parse(v.trim_end_matches('/')).ok())
        .is_some_and(|o| o.as_str().trim_end_matches('/') == url.as_str().trim_end_matches('/'))
}

/// Что делает: заголовки ключа источника. Принимает: полный URL и байты тела. Возвращает: пары (имя, значение).
/// Ошибки: секрет не введён или неверного вида.
fn headers(ctx: &Ctx, k: Kind, url: &Url, body: &[u8]) -> GatewayResult<Vec<(&'static str, String)>> {
    let secret = |n: &str| ctx.vault.get(n).map_err(|_| fail(ctx, format!("{}: секрет {n} не введён", k.label())));
    match k {
        Kind::Swaap => Ok(vec![("x-api-key", secret("swaap.api_key")?.trim().to_string())]),
        Kind::Renegade => {
            let key = secret("renegade.api_key")?.trim().to_string();
            let raw = secret("renegade.api_secret")?;
            let mac_key = base64::engine::general_purpose::STANDARD
                .decode(raw.trim())
                .ok()
                .filter(|b| b.len() == 32)
                .ok_or_else(|| fail(ctx, "Renegade: renegade.api_secret — не base64 32 байт"))?;
            let ms = ctx.int("renegade.quote_budget_ms")?;
            let exp = (chrono::Utc::now().timestamp_millis().max(0) as u64).saturating_add(ms).to_string();
            let path = match url.query() {
                Some(q) => format!("{}?{q}", url.path()),
                None => url.path().to_string(),
            };
            // Порядок по алфавиту: x-renegade-api-key < x-renegade-auth-expiration.
            let mut payload = path.into_bytes();
            payload.extend_from_slice(b"x-renegade-api-key");
            payload.extend_from_slice(key.as_bytes());
            payload.extend_from_slice(b"x-renegade-auth-expiration");
            payload.extend_from_slice(exp.as_bytes());
            payload.extend_from_slice(body);
            let mut mac = Hmac::<Sha256>::new_from_slice(&mac_key)
                .map_err(|_| fail(ctx, "Renegade: ключ HMAC не принят"))?;
            mac.update(&payload);
            let sig = base64::engine::general_purpose::STANDARD_NO_PAD.encode(mac.finalize().into_bytes());
            Ok(vec![("x-renegade-api-key", key), ("x-renegade-auth-expiration", exp), ("x-renegade-auth", sig)])
        }
    }
}
