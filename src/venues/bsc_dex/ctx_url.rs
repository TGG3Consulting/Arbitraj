//! Файл: venues/bsc_dex/ctx_url.rs
//! Что делает: адрес узла BSC из настройки с подстановкой ключа провайдера вместо {key} (ключ — секрет, в журнал адрес
//! не пишется) — часть окружения адаптера (ctx.rs).
//! Кто вызывает: node/rpc.rs, node/ws.rs, node/failover.rs, connection.rs, send/*.
//! От чего зависит: ctx.rs (Ctx, KEY_MARK), secrets (Vault), settings.
//! Секреты: ключ узла — свой у площадки «<имя>.<площадка>», иначе общий (node/failover.rs NODE_KEYS, аудит п. 3).
//! Настройки: адреса узла (bsc.node_http_url, bsc.node_ws_url и резервные) — имя передаёт вызывающий; читаются с областью площадки (решение 435, 433-ж: значение площадки DEX сильнее общего).

use zeroize::Zeroizing;

use crate::gateway::errors::GatewayError;

use super::ctx::{Ctx, KEY_MARK};

impl Ctx {
    /// Адрес узла из настройки с подстановкой ключа провайдера вместо {key} (ключ — секрет).
    /// Принимает: имя настройки адреса, имя секрета ключа. Возвращает: готовый адрес (в журнал его не писать).
    /// Ошибки: NotConfigured (адрес или ключ не задан), SecretsLocked.
    pub fn node_url(&self, setting: &str, secret: &str) -> Result<Zeroizing<String>, GatewayError> {
        let url = self
            .settings
            .text(setting, self.at())
            .map_err(|e| self.tag(e))?;
        self.with_key(&url, secret)
    }

    /// Подставляет ключ из секрета вместо {key}; нет метки — адрес как есть, секрет не нужен. Аудит settle-node п. 3: для
    /// ключа узла (node/failover.rs NODE_KEYS) сначала секрет площадки «<имя>.<площадка>», не введён — общее имя.
    /// Ошибки: SecretsLocked, NotConfigured (секрет не введён).
    pub fn with_key(&self, url: &str, secret: &str) -> Result<Zeroizing<String>, GatewayError> {
        if !url.contains(KEY_MARK) {
            return Ok(Zeroizing::new(url.to_string()));
        }
        let own = super::node::failover::NODE_KEYS
            .contains(&secret)
            .then(|| super::node::failover::venue_key(secret, self.place.id))
            .filter(|n| self.vault.has_secret(n));
        let key = self
            .vault
            .get(own.as_deref().unwrap_or(secret))
            .map_err(|e| self.tag(e))?;
        Ok(Zeroizing::new(url.replace(KEY_MARK, key.as_str())))
    }
}
