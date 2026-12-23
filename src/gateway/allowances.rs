//! Файл: gateway/allowances.rs
//! Что делает: решение 586 (TASKS №275, вариант 2 владельца) — объявление экрана «Разрешения»: по кошельку площадки DEX
//! список выданных разрешений (ERC-20 approve и разрешения Permit2), остаток на голове, когда монета последний раз шла в
//! сделке бота, используется ли получатель сейчас (он в текущих настройках), и отзыв неиспользуемого — только по
//! подтверждению владельца (оценка → отправка). Размер approve в сделках не меняется. Доделка: прежние исполнители
//! кошелька, «проверить адрес» (любой получатель по монетам кошелька) и запрет отзыва под незавершённую сделку.
//! Кто вызывает: api/allowances.rs (через Venue::allowances), реализация — venues/bsc_dex/venue_allow.rs.
//! От чего зависит: core/types (ChainTx). Настройки: нет.

use alloy_primitives::Address;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::core::types::ChainTx;

use super::errors::GatewayResult;

/// Монета сделок бота на площадке: адрес, DEX (id области «DEX») и пулы маршрутов, время последней сделки.
#[derive(Debug, Clone, Default)]
pub struct AllowanceUse {
    pub token: Address,
    pub ticker: String,
    pub dex: Vec<String>,
    pub pools: Vec<Address>,
    pub last: Option<DateTime<Utc>>,
}

/// Незавершённые сделки кошелька на площадке (для запрета отзыва).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenDeals {
    /// Сделка, которую бот ведёт сам и может продать на площадке (покупка, перевод, продажа, застрявшая монета): ей
    /// нужны и разрешения, и очередь кошелька — отзыва нет ни у кого.
    pub auto: Option<String>,
    /// Монеты всех незавершённых сделок, и остановленных, и ждущих человека: (монета, id сделки).
    pub coins: Vec<(Address, String)>,
}

/// Незавершённые сделки на момент вызова: перед отправкой отзыва читаются заново.
pub type OpenNow<'a> = &'a (dyn Fn() -> OpenDeals + Send + Sync);

/// Вид разрешения: обычный ERC-20 approve или разрешение внутри Permit2 (`via` — адрес Permit2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowanceKind {
    Erc20,
    Permit2,
}

/// Строка экрана «Разрешения».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllowanceRow {
    pub kind: AllowanceKind,
    pub token: Address,
    /// Тикер монеты из сделок (у расчётной монеты — venue.quote_asset); None — не известен.
    pub ticker: Option<String>,
    pub spender: Address,
    /// Permit2, через который выдано (kind = permit2); у ERC-20 — None.
    pub via: Option<Address>,
    /// Откуда получатель: «dex.router [id]», «исполнитель кошелька», «прежний исполнитель кошелька (запись …)», «пул
    /// маршрута», «введён вручную»; «(было)» — из истории настроек.
    pub role: String,
    /// Остаток разрешения на голове (минимальные единицы, десятичной строкой) и он же в монетах (None — decimals не
    /// прочитан или число не помещается).
    pub amount: String,
    pub coins: Option<String>,
    /// Без ограничения: максимум типа или больше всего выпуска монеты (totalSupply на том же блоке) — USDT BSC
    /// уменьшает и бесконечное разрешение, у UNI максимум 2^96 − 1.
    pub unlimited: bool,
    /// totalSupply не прочитан или равен 0: сравнить остаток не с чем (показывается число и отметка).
    pub supply_unread: bool,
    /// Срок разрешения Permit2 (секунды Unix); у ERC-20 — None.
    pub expiration: Option<u64>,
    /// Последняя сделка бота с этой монетой на площадке (по истории сделок); None — сделок не было.
    pub last_used: Option<DateTime<Utc>>,
    /// Получатель в текущих настройках площадки — отзыв недоступен.
    pub in_use: bool,
    /// Незавершённая сделка, под которую это разрешение может понадобиться, — причина; отзыв недоступен.
    pub hold: Option<String>,
}

/// Список экрана: строки с остатком > 0, блок чтения, сколько пар прочитано и сколько не ответило (откат, не ABI).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AllowanceList {
    pub rows: Vec<AllowanceRow>,
    pub block: u64,
    pub checked: usize,
    pub unread: usize,
}

/// Что отозвать (из строки экрана).
#[derive(Debug, Clone, Deserialize)]
pub struct RevokeReq {
    pub kind: AllowanceKind,
    pub token: Address,
    pub spender: Address,
    pub via: Option<Address>,
    /// Предел цены газа, подтверждённый в окне (wei). Для отправки обязателен: цена выше — транзакция не уходит.
    #[serde(default)]
    pub max_gas_price_wei: Option<String>,
}

/// Оценка отзыва — окно подтверждения: кому уходит транзакция, газ, цена, стоимость в нативной монете сети.
#[derive(Debug, Clone, Serialize)]
pub struct RevokeQuote {
    pub wallet: Address,
    /// Адрес транзакции: токен (ERC-20 approve(получатель, 0)) или Permit2 (lockdown).
    pub to: Address,
    pub call: String,
    pub gas: u64,
    /// Потолок цены газа сейчас (legacy — gasPrice, тип 2 — maxFeePerGas); cost — по нему. Отправка — не дороже
    /// предела, который подтвердил человек (RevokeReq.max_gas_price_wei).
    pub gas_price_wei: String,
    pub cost: String,
    pub gas_ticker: String,
    /// Остаток сейчас; «0» — отзывать нечего.
    pub amount: String,
}

/// Итог отзыва: транзакция (квитанция) или «уже 0» без транзакции.
#[derive(Debug, Clone, Serialize)]
pub struct Revoked {
    pub chain: Option<ChainTx>,
    /// Остаток после (чтение на голове).
    pub left: String,
    pub text: String,
}

/// Разрешения кошелька окружения площадки DEX (кошелёк — Ctx::bound адаптера).
#[async_trait]
pub trait Allowances: Send + Sync {
    /// Список выданных разрешений (остаток > 0). Принимает: монеты сделок бота, незавершённые сделки, адрес для
    /// проверки (Some — только он, по всем известным монетам кошелька; None — получатели из настроек, истории и
    /// сделок). Ошибки: кошелёк, настройки, база, узел.
    async fn list(&self, uses: Vec<AllowanceUse>, open: OpenDeals, check: Option<Address>) -> GatewayResult<AllowanceList>;
    /// Оценка отзыва (ничего не отправляет). Ошибки: NotApplicable — получатель используется или нужен незавершённой
    /// сделке, адрес не Permit2; узел.
    async fn revoke_quote(&self, r: RevokeReq, open: OpenNow<'_>) -> GatewayResult<RevokeQuote>;
    /// Отзыв по подтверждению: остаток 0 — без транзакции (повторное нажатие безвредно). Запрет и остаток проверяются
    /// ещё раз под местом в очереди кошелька. Ошибки: как revoke_quote, отправка.
    async fn revoke(&self, r: RevokeReq, open: OpenNow<'_>) -> GatewayResult<Revoked>;
}
