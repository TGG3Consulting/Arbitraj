//! Файл: venues/bsc_dex/quote/count.rs
//! Что делает: решение 642 — кто выполняет счёт маршрута котировки: параметр типа C у priced_by, priced_at и market_routes.
//! Выбор — при сборке, проверок во время работы нет:
//! - Direct — общий путь (финальная котировка, предпроверка, продажа, докупка, перегон, экран, снимок): enter пуст, run —
//!   сам вызов cpu::run, как до решения 642. Тип без данных: ни памяти, ни шагов не добавляет;
//! - size_memory::Memory — только котировка подбора объёма (venue.rs quote_for_size).
//!
//! Сторож — tests/size_memory_path_642.rs.
//! Кто вызывает: quote/{mod, market_selection}.rs, quote/size_memory/mod.rs.
//! От чего зависит: quote/cpu.rs.
//! Настройки: нет.

use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Quote, Side};
use crate::gateway::errors::GatewayResult;

use super::{Quoting, cpu, routing::Input};

/// Исполнитель счёта маршрута (см. шапку).
pub(super) trait Count: Send + Sized {
    /// Что вынесено из enter до run.
    type Seen: Send;

    /// Перед сборкой счёта. Принимает: котировку площадки и расчёта, входные данные, сравнение одиночных пулов, нативную
    /// сторону. Ошибок нет.
    fn enter(
        self,
        q: &Quoting,
        pick: &Quoting,
        i: &Input,
        single: bool,
        native: bool,
    ) -> Self::Seen;

    /// Счёт. Принимает: итог enter, котировку площадки, работу. Возвращает и ошибки: как cpu::run.
    fn run<F>(
        seen: Self::Seen,
        q: &Quoting,
        work: Pin<Box<F>>,
    ) -> impl Future<Output = GatewayResult<Quote>> + Send
    where
        F: Future<Output = GatewayResult<Quote>> + Send + 'static;
}

/// Общий путь: счёт как есть.
pub(super) struct Direct;

impl Count for Direct {
    type Seen = ();

    fn enter(self, _: &Quoting, _: &Quoting, _: &Input, _: bool, _: bool) {}

    fn run<F>(
        (): (),
        q: &Quoting,
        work: Pin<Box<F>>,
    ) -> impl Future<Output = GatewayResult<Quote>> + Send
    where
        F: Future<Output = GatewayResult<Quote>> + Send + 'static,
    {
        cpu::run(&q.ctx, work)
    }
}

impl Quoting {
    /// Котировка без проверки свежести блока и ленты событий — общий путь (priced_by с Direct). Принимает: монету,
    /// сторону, количество. Возвращает и ошибки: как priced_by.
    pub fn priced(
        &self,
        asset: &Asset,
        side: Side,
        qty: Decimal,
    ) -> impl Future<Output = GatewayResult<Quote>> {
        self.priced_by(asset, side, qty, Direct)
    }
}
