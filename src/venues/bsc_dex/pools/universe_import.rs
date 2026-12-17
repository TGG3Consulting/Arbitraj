//! Файл: venues/bsc_dex/pools/universe_import.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта «Сравнение источников разового импорта») — интерфейс
//! источника разового импорта старых пулов видов без перечисления по состоянию (V3-форки, Algebra, V4/Infinity, Balancer
//! V2, DODO и др.) там, где свой узел истории не хранит (BSC — окно 600 000 блоков, Base — с блока 58 000 000).
//! Источник даёт ТОЛЬКО адреса пулов и их токены (решение 58: «это список адресов, не цены»); каждый пул затем
//! сверяется на своём узле существующей проверкой вида; данные бирж не участвуют (С1).
//! Какой источник (CoinGecko megafilter при плане ≥ Analyst, Etherscan V2 платного уровня или платный архивный узел) —
//! вопрос Т5 Тиграну (design.md раздел 9); до ответа источника нет: `configured` отдаёт None, служба пишет в журнал
//! dex.universe и показывает на экране вселенной причину NO_SOURCE — не тихо. Подключить источник = реализовать
//! ImportSource и вернуть его из `configured` по своей настройке (оформить по правилам: каталог, SETTINGS_CASES,
//! FIRST_RUN, поле «Проверить подключение»).
//! Кто вызывает: pools/universe.rs (волна 1).
//! От чего зависит: ctx.rs, pools/universe_store.rs (UniPool), futures-util (BoxFuture).
//! Настройки: нет (появится с ответом Т5).

use std::sync::Arc;

use futures_util::future::BoxFuture;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::universe_store::UniPool;

/// Причина «импорт не идёт» — журнал dex.universe и экран вселенной.
pub const NO_SOURCE: &str = "старые пулы V3/V4 не загружены: источник импорта не задан";

/// Источник разового импорта списка пулов сети (см. шапку).
pub trait ImportSource: Send + Sync {
    /// Название для журнала и экрана (например «CoinGecko megafilter»).
    fn name(&self) -> &str;
    /// Пулы DEX `dex` сети площадки окружения с резервом не ниже `min_usd` (USD-монета сети): адрес и токены.
    /// Ошибки: связь, ответ источника не по документации, лимит.
    fn pools<'a>(&'a self, ctx: &'a Ctx, dex: &'a str, min_usd: rust_decimal::Decimal) -> BoxFuture<'a, GatewayResult<Vec<UniPool>>>;
    /// «Проверить подключение»: Ok — «Подключено»; Err — точная причина.
    fn check<'a>(&'a self, ctx: &'a Ctx) -> BoxFuture<'a, GatewayResult<()>>;
}

/// Источник импорта площадки окружения. None — не задан (до ответа Т5 — всегда). Ошибок нет.
pub fn configured(ctx: &Ctx) -> Option<Arc<dyn ImportSource>> {
    let _ = ctx;
    None
}

/// Состояние импорта для журнала и экрана: Ok(название источника) или Err(причина — NO_SOURCE). Ошибок нет.
pub fn state(ctx: &Ctx) -> Result<String, &'static str> {
    configured(ctx).map(|s| s.name().to_string()).ok_or(NO_SOURCE)
}
