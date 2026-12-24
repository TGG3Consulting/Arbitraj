//! Файл: core/types/pool_oracle.rs
//! Что делает: состояние пары PMM от оракула (`PoolState::OraclePmm`, решение 122 F, 3), точка лесенки цен пула и факты
//! устаревшей цены оракула (решение 585 ч. 4) — вынесено из pool.rs (правило 200 строк, Н9 критики 585 ч. 4); пути
//! `core::types::pool::{OraclePmmData, LadderPoint, OracleStale}` сохранены реэкспортом в pool.rs.
//! Кто вызывает: адаптер DEX (создаёт), ядро и интерфейс через PoolState.
//! От чего зависит: alloy-primitives, serde.
//! Настройки: нет.

use alloy_primitives::{Address, U256};
use serde::{Deserialize, Serialize};

/// Состояние пары PMM от оракула (решение 122 F, 3) — боксируется в `PoolState::OraclePmm`. Только то, что читается
/// по официальным интерфейсам: состояние оракула по базовой монете (цена, спред, коэффициент, «цена пригодна»),
/// пауза общего контракта и адрес его реализации (слот прокси EIP-1967). Своей математики обмена нет (развёрнутый код
/// закрыт): выход — по лесенке ответов квотера самого контракта на блоке (точно в точках, между ними — интерполяция).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OraclePmmData {
    /// Цена базовой монеты в котируемой (в десятичных оракула).
    pub price: U256,
    /// Спред, фикс-точка 18 знаков.
    pub spread: U256,
    /// Коэффициент проскальзывания, фикс-точка 18 знаков.
    pub coeff: U256,
    /// Оракул на этом блоке признаёт цену пригодной.
    pub feasible: bool,
    /// Обмены общего контракта приостановлены (paused()).
    pub paused: bool,
    /// Адрес реализации общего контракта за прокси (слот EIP-1967) на этом блоке.
    pub implementation: Address,
    /// Базовая монета пары — token0 пула (иначе token1).
    pub base_is_token0: bool,
    /// Лесенка цен пула (решение 122 F, 3): ответы квотера контракта на блоке — вход котируемой → выход базовой, по
    /// возрастанию входа; пусто — лесенка не задана или квотер не ответил (пара — только сигнал).
    pub ladder_quote_in: Vec<LadderPoint>,
    /// Лесенка: вход базовой → выход котируемой, по возрастанию входа.
    pub ladder_base_in: Vec<LadderPoint>,
    /// token0 САМОГО пула, когда порядок токенов пула не по адресу (решение 285: пул Metric OMM — обмену нужен его
    /// zeroForOne). None — у вида порядок не нужен (WooFi). `#[serde(default)]` — старые записи эпизодов.
    #[serde(default)]
    pub pool_token0: Option<Address>,
    /// Счёт LP и кредитные хранилища, деньги которых доступны нескольким разным пулам.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_accounts: Vec<Address>,
    /// Решение 585 ч. 4 (§5, Р1): цена оракула пула устарела на блоке чтения (запас свежести меньше
    /// dex.oracle_fresh_margin_s) — тогда `feasible = false`, а это — своя причина для кандидата и предпроверки
    /// (pools/oracle_fresh.rs why). None — проверка свежести у вида не делается или цена свежая. `#[serde(default)]` —
    /// старые записи читаются как None; None не пишется.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<OracleStale>,
    /// Решение 628: предел чаевых транзакции, wei за газ, — выше него пул платит меньше котировки (LunarBase,
    /// pools/lunar/tip.rs; судит exec/tip_gate.rs). None — цена от чаевых не зависит; None не пишется.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_limit: Option<u64>,
}

/// Решение 585 ч. 4: почему цена оракула пула признана устаревшей на блоке чтения (факты для причины и события
/// dex.oracle_stale). Время — секунды Unix; запас = время цены + предел − время блока.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OracleStale {
    /// Лента цены (id ленты Pyth или адрес ленты Chainlink) — для текста причины.
    pub feed: String,
    /// Время цены ленты (publishTime / updatedAt) на блоке чтения.
    pub publish_time: u64,
    /// Предел возраста цены из контракта пула/оракула, с.
    pub max_age_s: u64,
    /// Время блока чтения.
    pub block_time: u64,
    /// Запас до истечения на блоке чтения, с (меньше нуля — уже истекла).
    pub margin_s: i64,
    /// Значение dex.oracle_fresh_margin_s на момент чтения; None — настройка не задана.
    pub setting_s: Option<u64>,
    /// Лента не заведена у оракула (Pyth PriceFeedNotFound): цены нет вовсе, времена выше — нули. `#[serde(default)]`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_feed: bool,
}

/// Точка лесенки цен пула: точный вход и ответ квотера контракта (выход) на нём.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LadderPoint {
    pub amount_in: U256,
    pub amount_out: U256,
}
