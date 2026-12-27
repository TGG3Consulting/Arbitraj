//! Файл: gateway/modules.rs
//! Что делает: решение 610 — объявление размещения модулей рынка кошельком бота (вид DEX «…_module»: без своего модуля
//! DEX не подключается): оценка → подтверждение человека (байткод, аргументы, предел цены газа) → транзакция через
//! очередь кошелька → квитанция → сверка кода → запись адреса и хеша в настройки DEX. Так же записывается модуль, уже
//! стоящий в сети (по адресу, после той же сверки).
//! Кто вызывает: api/modules.rs (через Venue::modules), реализация — venues/bsc_dex/venue_module.rs.
//! От чего зависит: core/types (ChainTx). Настройки: нет.

use alloy_primitives::{Address, B256};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::core::types::ChainTx;

use super::errors::GatewayResult;

/// Аргумент конструктора модуля: имя в контракте, откуда взят (имя настройки или вид DEX), значение.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleArg {
    pub name: String,
    pub from: String,
    pub value: String,
}

/// Оценка размещения — окно подтверждения. Ничего не отправлено.
#[derive(Debug, Clone, Serialize)]
pub struct ModuleQuote {
    pub dex: String,
    /// Контракт: NablaModule, BrownFiModule, …
    pub module: String,
    pub chain_id: u64,
    pub wallet: Address,
    pub nonce: u64,
    /// Будущий адрес модуля при этом nonce.
    pub address: Address,
    pub gas: u64,
    /// Потолок цены газа сейчас. Отправка — не дороже предела, который подтвердил человек; стоимость считает окно:
    /// gas × предел + l1_fee_wei (ui/src/lib/moduleDeploy.js costOf).
    pub gas_price_wei: String,
    /// Плата L1 отдельным списанием (OP Stack), wei: предел цены газа её не покрывает. None — такой платы у сети нет.
    pub l1_fee_wei: Option<String>,
    pub gas_ticker: String,
    pub args: Vec<ModuleArg>,
    /// SHA-256 данных транзакции: код создания из сборки репозитория и аргументы.
    pub sha256: String,
    pub bytecode_len: usize,
    pub solc: String,
    /// keccak256 кода, который должен оказаться в сети.
    pub runtime_hash: B256,
    /// Почему DEX не подключится и с модулем: у адреса нет официального источника (строка справочника помечена). None —
    /// помехи нет.
    pub note: Option<String>,
}

/// Подтверждение размещения.
#[derive(Debug, Clone, Deserialize)]
pub struct ModuleDeployReq {
    pub dex: String,
    pub sha256: String,
    /// Предел цены газа, подтверждённый в окне (wei). Обязателен: цена выше — транзакция не уходит.
    #[serde(default)]
    pub max_gas_price_wei: Option<String>,
}

/// Итог: адрес, транзакция (None — модуль записан по адресу без транзакции), записан ли он в настройки, текст.
#[derive(Debug, Clone, Serialize)]
pub struct ModulePlaced {
    pub address: Address,
    pub chain: Option<ChainTx>,
    pub saved: bool,
    pub text: String,
}

/// Решение 704: запас ETH модуля (EtherVista: роутер берёт плату за продажу вперёд; каждая продажа возвращает запас).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleReserve {
    pub dex: String,
    pub module: Address,
    /// Владелец запаса: вносит и забирает только он.
    pub owner: Address,
    /// Кошелёк окружения — владелец запаса.
    pub mine: bool,
    pub balance_wei: String,
    pub gas_ticker: String,
}

/// Внести или забрать запас — по подтверждению человека.
#[derive(Debug, Clone, Deserialize)]
pub struct ModuleReserveReq {
    pub dex: String,
    pub amount_wei: String,
    /// true — забрать на кошелёк; false — внести с кошелька.
    pub take: bool,
    /// Предел цены газа, подтверждённый в окне (wei). Обязателен.
    #[serde(default)]
    pub max_gas_price_wei: Option<String>,
}

/// Размещение модулей рынка кошельком окружения площадки DEX.
#[async_trait]
pub trait Modules: Send + Sync {
    /// Оценка размещения модуля DEX `dex` (id области «DEX»). Ошибки: NotConfigured — не задан аргумент или настройка
    /// (с именем); NotApplicable — вид без модуля, чужая сеть, значение не из справочника, модуль уже записан; узел.
    async fn quote(&self, dex: &str) -> GatewayResult<ModuleQuote>;
    /// Размещение по подтверждению. Ошибки: как quote; QuoteMismatch — данные транзакции не те, что подтверждены;
    /// отправка (каналы, nonce, OutcomeUnknown).
    async fn deploy(&self, r: ModuleDeployReq) -> GatewayResult<ModulePlaced>;
    /// Записать модуль, уже стоящий по адресу, после сверки кода. Ошибки: как quote; InvalidAddress — код не тот.
    async fn record(&self, dex: &str, address: Address) -> GatewayResult<ModulePlaced>;
    /// Решение 704: запас ETH модуля сейчас. Ошибки: NotApplicable — у модуля этого DEX запаса нет; NotConfigured; узел.
    async fn reserve(&self, dex: &str) -> GatewayResult<ModuleReserve>;
    /// Внести или забрать запас. Ошибки: как reserve; NotApplicable — кошелёк не владелец, сумма или предел не заданы, запаса
    /// меньше; отправка (каналы, nonce, OutcomeUnknown).
    async fn move_reserve(&self, r: ModuleReserveReq) -> GatewayResult<ModulePlaced>;
}
