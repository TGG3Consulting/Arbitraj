//! Файл: venues/bsc_dex/ctx.rs
//! Что делает: общее окружение адаптера DEX — настройки (площадка, DEX/вид пула, канал), секреты,
//! HTTP-клиент, журнал, запись сырых сообщений — и чтение настроек в одном месте.
//! Адрес узла с ключом провайдера (node_url, with_key) — ctx_url.rs. Кошелёк счёта (решение 132) — ctx_wallet.rs.
//! chainId площадки для горячего пути (поле evm_chain, Ctx::chain_id; ревью t235) — ctx_chain.rs.
//! Кто вызывает: все файлы адаптера DEX.
//! От чего зависит: settings, secrets, storage (journal, raw_log), core/types.
//! Решение 435 (433-г): id площадки — поле Ctx.place (ctx_place.rs, из main.rs), а не константа: тот же код обслуживает
//! площадки DEX разных сетей (bsc_dex, arb_dex).
//! Настройки: venue.* и feed.* с областью своей площадки (bsc_dex, arb_dex), dex.* (область «DEX»), channel.* (область «канал»),
//! bsc.node_ws_url, bsc.node_http_url, http.timeout_ms (docs/SETTINGS.md).
//! Секреты: ключи кошельков (имя — у записи кошелька, settings/accounts/), bsc.node_ws_key, bsc.node_http_key, channel.<id>.key (docs/SECURITY.md).

use std::time::Duration;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::VenueId;

/// Подпись источника узла BSC в текстах ошибок (node/rpc.rs, node/ws.rs SOURCE) — у площадки другой сети её заменяет
/// tag (аудит settle-node п. 7).
const NODE_BSC: &str = "узел BSC";
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::secrets::Vault;
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::settings::store::Store;
use crate::storage::journal::{Journal, Level};
use crate::storage::raw_log::RawLog;

pub use super::ctx_place::{BSC_ID, Place};
/// Имя секрета ключа прежнего единственного кошелька (secrets::KNOWN) — теперь источник кошелька переноса
/// (решение 132, settings/accounts/migrate.rs); ключи кошельков берутся по записи кошелька (ctx_wallet.rs).
pub const SECRET_WALLET_KEY: &str = "bsc_dex.wallet_key";
/// Метка в адресе узла или канала, на место которой ставится ключ провайдера (docs/SETTINGS.md, «Узел BSC»).
pub const KEY_MARK: &str = "{key}";

/// Окружение адаптера. Дешёво клонируется.
#[derive(Clone)]
pub struct Ctx {
    pub settings: Store,
    pub vault: Vault,
    pub http: reqwest::Client,
    pub journal: Journal,
    pub raw: RawLog,
    /// Общая очередь запросов к узлу HTTP (node/pace.rs).
    pub pace: super::node::pace::Pace,
    /// Резервный узел: удержание на нём после сбоя основного (node/failover.rs).
    pub failover: super::node::failover::Failover,
    /// Решение 416 (ревью М-1): подтверждённая сеть узлов HTTP (адрес → chainId) — сверка перед подписью
    /// (node/chain_seen.rs).
    pub chains: super::node::chain_seen::Seen,
    /// Справочник пулов от индексатора: очередь запросов и состояние (directory/, решение 58).
    pub index: super::directory::Directory,
    /// Счёт (кошелёк) DEX, к которому привязано окружение (решение 132, ctx_wallet.rs). None — без счёта: только
    /// чтение и симуляции от кошелька строки «пробы»; подписать и отправить транзакцию нельзя.
    pub account: Option<String>,
    /// Решение 435 (433-г): площадка окружения — свой id и все площадки DEX процесса (ctx_place.rs).
    pub place: Place,
    /// Ревью t235 (решение 461): chainId сети площадки (dex.evm_chain_id) — ячейка горячего пути (ctx_chain.rs,
    /// Ctx::chain_id): без строк и замков, перечитывается по изменению настройки.
    pub evm_chain: super::ctx_chain::ChainCell,
    /// Решение 570 (стык этапа 0): окружение служб вселенной DEX ↔ DEX — своя очередь к узлу; None — рынок, сделка и
    /// котировка цикла (все окружения на этапе 0).
    pub service: Option<super::ctx_service::ServiceQueue>,
    /// Решение 570: запросы рынка площадки Trade/Check на узле — уступка узла службам (ctx_service.rs).
    pub urgent: super::ctx_service::Urgent,
    /// Решение 571 (стык этапа 0): окружение обмена выручки — exec_info отдаёт исполнитель кошелька, не заёмщика;
    /// false везде, кроме окружения обмена (этап 6).
    pub convert: bool,
    /// Решение 563 (суд С-2г-2): окружение вселенной DEX ↔ DEX (службы — parts_universe.rs service_of, котировка и
    /// сделка цикла — trade_ctx): только у него проверка и котировка пула могут взять ключ из карт вселенной
    /// (universe_aqua.rs, universe_ambient.rs). false — рынок и все прочие окружения.
    pub universe: bool,
}

impl Ctx {
    /// Идентификатор площадки в формате ядра. Ошибок нет.
    pub fn venue(&self) -> VenueId {
        VenueId(self.place.id.to_string())
    }

    /// Область настроек площадки (venue = id площадки окружения). Ошибок нет.
    pub fn at(&self) -> At<'static> {
        At {
            venue: Some(self.place.id),
            coin: None,
        }
    }

    /// Целое из настроек площадки. Ошибки: NotConfigured, Internal.
    pub fn int(&self, name: &str) -> Result<u64, GatewayError> {
        self.settings
            .integer(name, self.at())
            .map_err(|e| self.tag(e))
    }

    /// Десятичное число из настроек площадки. Ошибки: NotConfigured, Internal.
    pub fn dec(&self, name: &str) -> Result<Decimal, GatewayError> {
        self.settings
            .decimal(name, self.at())
            .map_err(|e| self.tag(e))
    }

    /// Текст (или вариант выбора) из настроек площадки. Ошибки: NotConfigured, Internal.
    pub fn text(&self, name: &str) -> Result<String, GatewayError> {
        self.settings.text(name, self.at()).map_err(|e| self.tag(e))
    }

    /// Да/нет из настроек площадки. Ошибки: NotConfigured, Internal.
    pub fn flag(&self, name: &str) -> Result<bool, GatewayError> {
        self.settings.flag(name, self.at()).map_err(|e| self.tag(e))
    }

    /// Адрес контракта из настроек площадки. Ошибки: NotConfigured, Internal.
    pub fn addr(&self, name: &str) -> Result<Address, GatewayError> {
        self.settings
            .address(name, self.at())
            .map_err(|e| self.tag(e))
    }

    /// Настройка области «DEX» (id — имя DEX или вид пула). Ошибки: NotConfigured, Internal.
    pub fn dex_addr(&self, name: &str, id: &str) -> Result<Address, GatewayError> {
        let scope = Scope::Dex(id.to_string());
        self.settings
            .address_in(name, &scope)
            .map_err(|e| self.tag(e))
    }

    /// Да/нет в области «DEX». Ошибки: NotConfigured, Internal.
    pub fn dex_flag(&self, name: &str, id: &str) -> Result<bool, GatewayError> {
        let scope = Scope::Dex(id.to_string());
        self.settings.flag_in(name, &scope).map_err(|e| self.tag(e))
    }

    /// Целое в области «DEX». Ошибки: NotConfigured, Internal.
    pub fn dex_int(&self, name: &str, id: &str) -> Result<u64, GatewayError> {
        let scope = Scope::Dex(id.to_string());
        self.settings
            .integer_in(name, &scope)
            .map_err(|e| self.tag(e))
    }

    /// Десятичное число в области «DEX». Ошибки: NotConfigured, Internal.
    pub fn dex_dec(&self, name: &str, id: &str) -> Result<Decimal, GatewayError> {
        let scope = Scope::Dex(id.to_string());
        self.settings
            .decimal_in(name, &scope)
            .map_err(|e| self.tag(e))
    }

    /// Текст в области «DEX». Ошибки: NotConfigured, Internal.
    pub fn dex_text(&self, name: &str, id: &str) -> Result<String, GatewayError> {
        let scope = Scope::Dex(id.to_string());
        self.settings.text_in(name, &scope).map_err(|e| self.tag(e))
    }

    /// Список строк в области «DEX» (вид TextList). Ошибки: NotConfigured (не задан), Internal (не список строк).
    pub fn dex_list(&self, name: &str, id: &str) -> Result<Vec<String>, GatewayError> {
        let v = self.settings.get_exact(name, &Scope::Dex(id.to_string()));
        let v = v.ok_or_else(|| {
            let m = format!("Не задана настройка {name} [dex:{id}] — задайте её в интерфейсе");
            self.not_set(name, m)
        })?;
        let list = v.as_array().and_then(|a| {
            a.iter()
                .map(|x| x.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        });
        list.ok_or_else(|| self.err(ErrorCode::Internal, format!("{name}: хранится не списком")))
    }

    /// Целое из настроек всей системы (например http.timeout_ms). Ошибки: NotConfigured, Internal.
    pub fn global_int(&self, name: &str) -> Result<u64, GatewayError> {
        self.settings
            .integer(name, At::default())
            .map_err(|e| self.tag(e))
    }

    /// Таймаут ответа внешнего сервиса (http.timeout_ms): HTTP узла и ответы узла по WebSocket.
    /// Ошибки: NotConfigured, Internal.
    pub fn timeout(&self) -> Result<Duration, GatewayError> {
        Ok(Duration::from_millis(self.global_int("http.timeout_ms")?))
    }

    /// Сроки и пределы HTTP-обмена (gateway/http.rs): http.timeout_ms, http.body_idle_ms, http.total_ms,
    /// http.max_body_bytes. Ошибки: NotConfigured (любая не задана), Internal.
    pub fn limits(&self) -> Result<crate::gateway::http::Limits, GatewayError> {
        let ms = |n: &str| self.global_int(n).map(Duration::from_millis);
        Ok(crate::gateway::http::Limits {
            head: self.timeout()?,
            idle: ms("http.body_idle_ms")?,
            total: ms("http.total_ms")?,
            max_bytes: self.global_int("http.max_body_bytes")? as usize,
        })
    }

    /// Ошибка «настройка не задана или задана неверно» с её именем (GatewayError.setting): по имени пул, брошенный
    /// из-за неё, вернётся в чтение, когда её зададут. Принимает: имя, текст. Ошибок нет.
    pub fn not_set(&self, name: &str, message: impl Into<String>) -> GatewayError {
        self.tag(GatewayError::not_set(None, name, message))
    }

    /// Проставляет в ошибке площадку окружения. Аудит settle-node п. 7: у площадки другой сети подпись источника
    /// «узел BSC» (node/rpc.rs, node/ws.rs SOURCE) в тексте заменяется сетью площадки (ctx_place.rs net_label); у
    /// площадки записей без сети старой базы (решение 531, legacy_records) текст прежний. Ошибок нет.
    pub fn tag(&self, mut e: GatewayError) -> GatewayError {
        e.venue = Some(self.venue());
        if !self.legacy_records() && e.message.contains(NODE_BSC) {
            e.message = e
                .message
                .replace(NODE_BSC, &format!("узел {}", self.net_label()));
        }
        e
    }

    /// Ошибка с площадкой окружения (и подписью сети — tag). Принимает: код, текст. Возвращает: GatewayError.
    pub fn err(&self, code: ErrorCode, message: impl Into<String>) -> GatewayError {
        self.tag(GatewayError::new(code, None, message))
    }

    /// Запись в журнал с площадкой окружения (ошибка базы уже выведена журналом в лог процесса).
    /// Принимает: уровень, вид записи, текст, данные. Ошибок не возвращает.
    pub async fn log(
        &self,
        level: Level,
        kind: &str,
        message: impl Into<String>,
        data: Option<serde_json::Value>,
    ) {
        let _ = self
            .journal
            .write(level, kind, Some(self.place.id), message, data)
            .await;
    }
}
