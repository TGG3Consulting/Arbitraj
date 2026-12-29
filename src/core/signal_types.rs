//! Файл: core/signal_types.rs
//! Что делает: типы сигнала (шаг 3 ТЗ) — цены направления, состояние направления и строка «Живого экрана».
//! Вынесены из core/signal.rs (ориентир 200 строк); signal.rs их реэкспортирует — пути signal::Prices и т. д. прежние.
//! Кто вызывает: core/signal.rs, core/evaluate.rs, core/prices.rs и все, кто читает строки «Живого экрана».
//! От чего зависит: core/types (Direction), core/signal_fast.rs (Trigger, решение 317).
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;

use super::signal_fast::Trigger;
use crate::core::types::Direction;

/// Котировка продажи в собственных единицах площадки B.
#[derive(Debug, Clone, Serialize)]
pub struct VenueSale {
    pub price: Decimal,
    pub qty: Decimal,
}

/// Цены направления на объём сравнения, в единицах покупки A (prices.rs).
#[derive(Debug, Clone, Serialize)]
pub struct Prices {
    /// Средняя цена покупки на A.
    pub buy: Decimal,
    /// Средняя цена продажи на B, приведённая к единице покупки A для сравнения.
    pub sell: Decimal,
    /// Исходные цена и глубина B при отличающихся единицах. Отметки стакана и σ берут их.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub venue_sale: Option<VenueSale>,
    /// Сумма процентных комиссий обеих сторон, которых нет в цене (торговая комиссия биржи), %.
    pub fees_pct: Decimal,
    /// Объём сравнения, монет: меньшая из глубин на потолке (решение 87) или, если задан signal.probe_usd, на объёме
    /// проверки сигнала (решение 260, core/signal_probe.rs).
    pub qty: Decimal,
    /// Решение 317 (страховка): время, на которое рассчитана котировка покупки на A (Quote.at; у биржи — время
    /// получения кадра стакана адаптера, по которому сделана котировка, gateway/frozen.rs).
    pub buy_at: DateTime<Utc>,
    /// То же для продажи на B.
    pub sell_at: DateTime<Utc>,
    /// Решение 770: цены сторон в валюте их пар (продажа — в единицах B): их пишет ряд σ, чтобы смена K не выглядела скачком цены. None —
    /// перевода через K не было.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<(Decimal, Decimal)>,
}

/// Состояние направления на «Живом экране».
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum State {
    /// Нет цены на одной из сторон — причина: вид, сторона, площадка и прежний текст (решение 510, core/no_price.rs).
    NoPrice(super::no_price::NoPriceReason),
    /// Не заданы пороги фильтра шума.
    NotConfigured(String),
    /// Спред не покрывает комиссии.
    Below,
    /// Спред выше порога, но ещё не продержался нужное время / число обновлений.
    Holding,
    /// Спред аномально велик — нужна перепроверка статусов ввода и вывода.
    Anomaly,
    /// Пауза направления после сделки или ошибки.
    Cooldown { until: DateTime<Utc> },
    /// Кандидат: прошёл порог и все фильтры — уходит в полный расчёт.
    Candidate,
    /// Налоги монеты ещё не проверены (решение 30): строка видна, торговли нет — причина ожидания.
    TaxesNotChecked(String),
    /// Решение 528: покупка на бирже A отказана «не хватает средств» — направление ждёт пополнения A (route_funds.rs).
    FundsWait {
        venue: crate::core::types::VenueId,
        since: DateTime<Utc>,
    },
}

/// Строка «Живого экрана».
#[derive(Debug, Clone, Serialize)]
pub struct SpreadView {
    pub direction: Direction,
    pub prices: Option<Prices>,
    /// Грубый спред, %.
    pub spread_pct: Option<Decimal>,
    pub state: State,
    /// С какого момента спред держится выше порога.
    pub above_since: Option<DateTime<Utc>>,
    /// Сколько обновлений подряд выше порога.
    pub updates: u64,
    pub at: DateTime<Utc>,
    /// Что запустило пересчёт (решения 317, 318).
    pub trigger: Trigger,
    /// Решение 317: кандидат выдан без удержания (событие пула, стакан биржи стоит).
    pub skipped_hold: bool,
    /// Решение 317: сколько мс не менялись уровни стакана биржи на объёме сравнения (только биржа ↔ DEX; отметка из
    /// состояния рынка ядра, book_still.rs).
    pub cex_still_ms: Option<u64>,
    /// Решение 318: срок дозревания «держится» — таймер сам поставит пересчёт (только при signal.hold_timer = да).
    pub ripen_at: Option<DateTime<Utc>>,
    /// Замер (решения 317, 322): первое событие пула пересчёта пришло в поток тика (только запуск «событие пула»).
    pub pool_at: Option<DateTime<Utc>>,
    /// Замер: номер блока состояния пула этого события.
    pub pool_block: Option<u64>,
    /// Замер: начало пересчёта монеты.
    pub eval_started: Option<DateTime<Utc>>,
}
