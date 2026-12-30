//! Файл: venues/kraken/ctx.rs
//! Что делает: общее окружение адаптера Kraken — настройки площадки, секреты (ключ и секрет), HTTP-клиент, журнал,
//! запись сырых сообщений, чтение настроек площадки в одном месте и ОДНА полоса подписанных запросов на ключ (lane):
//! nonce растёт строго, и запросы одним ключом уходят по одному — следующий только после ответа предыдущего.
//! Кто вызывает: все файлы адаптера Kraken, main.rs (создаёт).
//! От чего зависит: settings, secrets, storage (journal, raw_log), core/types.
//! Настройки: venue.* с областью «kraken» (docs/SETTINGS.md); секреты kraken.api_key, kraken.api_secret
//! (docs/SECURITY.md).
//!
//! Официально (https://docs.kraken.com/exchange/guides/rest/authentication.md): nonce — «always increasing, unsigned
//! 64-bit integer» на ключ; запросы одним ключом, пришедшие не по порядку, — «EAPI:Invalid nonce», повторные — временный
//! бан. Поэтому все подписанные запросы (спот /0/private и Funding /funding) идут через одну полосу: nonce берётся и
//! запрос отправляется под одним замком. Passphrase у Kraken нет; OTP (2FA на ключе) ботом не поддерживается.

use std::sync::Arc;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::core::types::{Cash, VenueId};
use crate::gateway::errors::GatewayError;
use crate::secrets::Vault;
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::Journal;
use crate::storage::raw_log::RawLog;

/// Идентификатор площадки: по нему ищутся её настройки и секреты.
pub const ID: &str = "kraken";
/// Имя секрета API-ключа (тот же список — secrets::KNOWN, для интерфейса).
pub const SECRET_API_KEY: &str = "kraken.api_key";
/// Имя секрета приватного ключа (Base64, подпись HMAC-SHA512).
pub const SECRET_API_SECRET: &str = "kraken.api_secret";

/// Ключ и секрет — только в памяти, затираются при удалении.
pub struct Keys {
    pub key: Zeroizing<String>,
    pub secret: Zeroizing<String>,
}

/// Окружение адаптера. Дешёво клонируется.
#[derive(Clone)]
pub struct Ctx {
    pub settings: Store,
    pub vault: Vault,
    pub http: reqwest::Client,
    pub journal: Journal,
    pub raw: RawLog,
    /// Полоса подписанных запросов ключа: последний выданный nonce. Замок держится от выдачи nonce до ответа.
    pub lane: Arc<tokio::sync::Mutex<u64>>,
}

impl Ctx {
    /// Окружение с новой полосой запросов. Принимает: настройки, секреты, HTTP, журнал, сырой журнал.
    pub fn new(
        settings: Store,
        vault: Vault,
        http: reqwest::Client,
        journal: Journal,
        raw: RawLog,
    ) -> Self {
        Self {
            settings,
            vault,
            http,
            journal,
            raw,
            lane: Arc::new(tokio::sync::Mutex::new(0)),
        }
    }

    /// Идентификатор площадки в формате ядра.
    pub fn venue(&self) -> VenueId {
        VenueId(ID.to_string())
    }

    /// Область настроек площадки.
    pub fn at(&self) -> At<'static> {
        At {
            venue: Some(ID),
            coin: None,
        }
    }

    /// Целое из настроек площадки. Ошибка NotConfigured — не задано.
    pub fn int(&self, name: &str) -> Result<u64, GatewayError> {
        self.settings
            .integer(name, self.at())
            .map_err(|e| self.tag(e))
    }

    /// Текст из настроек площадки. Ошибка NotConfigured — не задано.
    pub fn text(&self, name: &str) -> Result<String, GatewayError> {
        self.settings.text(name, self.at()).map_err(|e| self.tag(e))
    }

    /// Основная валюта биржи (settings/venue_quotes.rs, решение 770). Ошибка NotConfigured — не задана.
    pub fn quote_asset(&self) -> Result<String, GatewayError> {
        crate::settings::venue_quotes::base(&self.settings, self.at()).map_err(|e| self.tag(e))
    }

    /// Тикер валюты пары (решение 770). Ошибка NotConfigured — основная валюта не задана.
    pub fn quote_of(&self, cash: &Cash) -> Result<String, GatewayError> {
        crate::settings::venue_quotes::name(&self.settings, self.at(), cash).map_err(|e| self.tag(e))
    }

    /// Подпись валюты по тикеру: основная — Base (решение 770). Ошибка NotConfigured — основная валюта не задана.
    pub fn cash_of(&self, quote: &str) -> Result<Cash, GatewayError> {
        Ok(crate::settings::venue_quotes::label(&self.quote_asset()?, quote))
    }

    /// Да/нет из настроек площадки. Ошибка NotConfigured — не задано.
    pub fn flag(&self, name: &str) -> Result<bool, GatewayError> {
        self.settings.flag(name, self.at()).map_err(|e| self.tag(e))
    }

    /// Сроки и пределы HTTP-обмена (gateway/http.rs): http.timeout_ms, http.body_idle_ms, http.total_ms,
    /// http.max_body_bytes. Ошибки: NotConfigured (любая не задана).
    pub fn limits(&self) -> Result<crate::gateway::http::Limits, GatewayError> {
        let int = |n: &str| {
            self.settings
                .integer(n, At::default())
                .map_err(|e| self.tag(e))
        };
        Ok(crate::gateway::http::Limits {
            head: Duration::from_millis(int("http.timeout_ms")?),
            idle: Duration::from_millis(int("http.body_idle_ms")?),
            total: Duration::from_millis(int("http.total_ms")?),
            max_bytes: int("http.max_body_bytes")? as usize,
        })
    }

    /// Таймаут HTTP из настроек системы (время на подключение WebSocket). Ошибка NotConfigured — не задано.
    pub fn http_timeout(&self) -> Result<Duration, GatewayError> {
        let ms = self
            .settings
            .integer("http.timeout_ms", At::default())
            .map_err(|e| self.tag(e))?;
        Ok(Duration::from_millis(ms))
    }

    /// Адреса REST: основной (venue.rest_url, официально https://api.kraken.com — без «/0»: пути /0/… и /funding/…
    /// адаптер добавляет сам) и, если задан, резервный (venue.rest_fallback_url) — только при сбое сети.
    /// Ошибка NotConfigured — не задан основной.
    pub fn rest_urls(&self) -> Result<Vec<String>, GatewayError> {
        let mut urls = vec![self.text("venue.rest_url")?];
        if let Ok(fallback) = self.text("venue.rest_fallback_url") {
            urls.push(fallback);
        }
        Ok(urls
            .into_iter()
            .map(|u| u.trim_end_matches('/').to_string())
            .collect())
    }

    /// Ключ и секрет. Ошибки: SecretsLocked, NotConfigured (секрет не введён).
    pub fn keys(&self) -> Result<Keys, GatewayError> {
        Ok(Keys {
            key: self.vault.get(SECRET_API_KEY).map_err(|e| self.tag(e))?,
            secret: self.vault.get(SECRET_API_SECRET).map_err(|e| self.tag(e))?,
        })
    }

    /// Проставляет в ошибке площадку Kraken.
    pub fn tag(&self, mut e: GatewayError) -> GatewayError {
        e.venue = Some(self.venue());
        e
    }

    /// Запись в журнал от имени Kraken. Принимает: уровень, код записи, текст. Ошибок нет (сбой журнала не мешает).
    pub async fn log(&self, level: crate::storage::journal::Level, code: &str, msg: String) {
        let _ = self.journal.write(level, code, Some(ID), msg, None).await;
    }
}

impl Ctx {
    /// Решение 178: HTTP-клиент REST площадки — с исходящего адреса venue.local_ip, если он задан
    /// (gateway/http_bind.rs); иначе общий. Ошибки: NotConfigured — не IP-адрес; Internal — клиент не собран.
    pub fn client(&self) -> Result<reqwest::Client, crate::gateway::errors::GatewayError> {
        crate::gateway::http_bind::client(&self.http, &self.settings, ID).map_err(|e| self.tag(e))
    }
}
