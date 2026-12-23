//! HTTPS API Tristero V3: POST /quotes/ (котировка, подписи нет) и POST /orders/ (однократная публикация подписи).
//! Базовый адрес — tristero.base_url (SDK npm tristero 3.0.0-beta.4, dist/v3/urls.js PRODUCTION: шлюз …workers.dev/v3),
//! только официальный (рекомендация «Первого запуска» площадки); X-API-Key — если секрет tristero.api_key введён (SDK V3
//! ключа не шлёт). Адрес docs.tristero.com (api.tristero.com/v2) — прежняя версия с другой подписью (bytes[]).
//! Без перенаправлений и повторов; 429/503 с Retry-After — пауза адреса (quote/rfq_feed.rs Endpoint).
//! Кто вызывает: market.rs (quote), execute.rs (publish). От чего зависит: gateway/http.rs, settings/recommendations.rs.
//! Настройки: tristero.base_url; секрет tristero.api_key.
use crate::{
    gateway::{
        errors::{ErrorCode, GatewayError, GatewayResult},
        http,
    },
    venues::bsc_dex::{ctx::Ctx, quote::rfq_feed::Endpoint},
};
use reqwest::{Client, Url, header::HeaderValue};
use serde_json::Value;
use std::sync::OnceLock;

fn fail(ctx: &Ctx, m: impl Into<String>) -> GatewayError {
    ctx.err(ErrorCode::BadResponse, m)
}

/// Что делает: один POST. Принимает: путь («/quotes/», «/orders/»), тело. Возвращает: JSON ответа.
/// Ошибки: адрес не официальный, сеть, HTTP не 2xx (в тексте — код и поле detail или error), ответ не JSON.
pub(super) async fn post(ctx: &Ctx, path: &str, body: &Value) -> GatewayResult<Value> {
    let base = ctx.text("tristero.base_url")?;
    let root = Url::parse(base.trim_end_matches('/')).map_err(|_| fail(ctx, "Tristero: некорректный tristero.base_url"))?;
    let official = crate::settings::recommendations::venue_value("tristero.base_url", ctx.place.id)
        .and_then(|v| Url::parse(v.trim_end_matches('/')).ok())
        .is_some_and(|o| o.as_str().trim_end_matches('/') == root.as_str().trim_end_matches('/'));
    if root.scheme() != "https" || !root.username().is_empty() || root.password().is_some() || root.query().is_some() || !official {
        return Err(fail(ctx, "Tristero: tristero.base_url — только официальный HTTPS адрес из «Первого запуска»"));
    }
    let url = Url::parse(&format!("{}{path}", root.as_str().trim_end_matches('/')))
        .map_err(|_| fail(ctx, "Tristero: некорректный путь API"))?;
    let endpoint = Endpoint::available(&root, ctx).ok_or_else(|| fail(ctx, "Tristero: недоступна сеть или действует Retry-After"))?;
    static CLIENT: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| Client::builder().redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never()).build())
        .as_ref()
        .map_err(|_| fail(ctx, "Tristero: не удалось открыть HTTPS"))?;
    let mut req = client.post(url).json(body);
    if ctx.vault.has_secret("tristero.api_key") {
        let key = ctx.vault.get("tristero.api_key").map_err(|_| fail(ctx, "Tristero: ключ недоступен"))?;
        let mut h = HeaderValue::from_str(key.trim()).map_err(|_| fail(ctx, "Tristero: неверный формат ключа API"))?;
        h.set_sensitive(true);
        req = req.header("X-API-Key", h);
    }
    let reply = http::exchange_full(req, ctx.limits()?).await.map_err(|_| fail(ctx, "Tristero: полный ответ не получен"))?;
    endpoint.record(&reply);
    let status = reply.status;
    let data: Value = serde_json::from_str(&reply.text).map_err(|_| fail(ctx, format!("Tristero: HTTP {}, ответ не JSON", status.as_u16())))?;
    if !status.is_success() {
        let why: String = data.get("detail").or_else(|| data.get("error")).and_then(Value::as_str).unwrap_or("запрос отклонён").chars().take(160).collect();
        return Err(fail(ctx, format!("Tristero: HTTP {}, {why}", status.as_u16())));
    }
    Ok(data)
}
