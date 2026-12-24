//! Файл: core/size_cover.rs
//! Что делает: решение 602 (t159 рев.1, теорема 5) — закрытие отрезка объёмов [lo, hi] верхом прибыли на ОДНОМ снимке
//! рынка: участок между посчитанными шагами закрыт, если верх на нём не проходит порог %, или
//! - проходящего объёма ещё нет: верх < порога прибыли (без допуска g — иначе потерялся бы объём с прибылью у порога);
//! - проходящий есть: верх ≤ его прибыль + g.
//!
//! Участок с наибольшим верхом — первым: сначала касательная стороны DEX (адаптер, без котировок), не закрылся — расчёт
//! точки. Все закрыты ⇒ лучше найденного больше чем на g нет, а без найденного проходящих на снимке нет.
//! Остановки: предел расчётов N, есть ждущие (free = нет), сбой расчёта — остаток честно в left. Отмена безопасна.
//! Здесь — типы; ход — size_cover_run.rs.
//! Кто вызывает: core/size_check.rs, тесты.
//! От чего зависит: core/size_upper.rs, size_cover_run.rs.
//! Настройки: нет (g и N — в Goal).

use async_trait::async_trait;
use rust_decimal::Decimal;

pub use super::size_cover_run::Run;
use super::size_upper::{Line, Top};

/// Пороги направления, допустимый недобор g и предел расчётов N.
#[derive(Debug, Clone, Copy)]
pub struct Goal {
    pub min_usd: Decimal,
    pub min_pct: Decimal,
    pub gap: Decimal,
    pub extra: u32,
}

impl Goal {
    /// Участок с верхом t закрыт при лучшем найденном `star` (см. шапку). Ошибок нет.
    pub fn closed(&self, star: Option<(u64, Decimal)>, t: &Top) -> bool {
        match star {
            None => t.fails(self.min_usd),
            Some((_, p)) => t.u <= p + self.gap || t.v.is_some_and(|v| v < Decimal::ZERO),
        }
    }

    /// Значение верха, которого достаточно для закрытия: без найденного — чуть ниже порога (строго). Ошибок нет.
    pub fn enough(&self, star: Option<(u64, Decimal)>) -> Decimal {
        let digit = self.gap.scale().max(self.min_usd.scale()) + 1;
        match star {
            None => self.min_usd - Decimal::new(1, digit.min(Decimal::MAX_SCALE)),
            Some((_, p)) => p + self.gap,
        }
    }
}

/// Расчёт точки: прибыль, % и виды пулов маршрута (биржа ↔ биржа — «book»).
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub profit: Decimal,
    pub pct: Decimal,
    pub kinds: Vec<&'static str>,
}

/// Посчитанная точка против верха: при сверке верх — с касательной в этой точке.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// Номер шага.
    pub n: u64,
    pub spot: Spot,
    pub upper: Decimal,
    /// Прошла оба порога.
    pub pass: bool,
}

/// Снимок рынка: расчёт точки и касательная стороны DEX.
#[async_trait]
pub trait Ground: Send {
    /// Расчёт на объём q; None — объём недопустим. Ошибки: текст — считать дальше нельзя.
    async fn point(&mut self, q: Decimal) -> Result<Option<Spot>, String>;
    /// Прямая стороны DEX, тесная в x, с множителем k; нужное значение — want. None — касательных нет. Ошибки: текст.
    async fn tangent(
        &mut self,
        x: Decimal,
        k: Decimal,
        want: Decimal,
    ) -> Result<Option<Line>, String>;
    /// Можно ли тратить расчёт сейчас: никто не ждёт места. Ошибок нет.
    fn free(&self) -> bool;
}

/// Нарушение: расчёт выше верха на том же снимке.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Broken {
    pub q: Decimal,
    pub profit: Decimal,
    pub upper: Decimal,
}

/// Итог закрытия.
#[derive(Debug, Clone, Default)]
pub struct Cover {
    /// Лучший посчитанный на снимке объём, проходящий оба порога: номер шага и прибыль.
    pub star: Option<(u64, Decimal)>,
    /// Нижний край отрезка, номер шага.
    pub lo: u64,
    /// Прежний объём, номер шага (None — не задан или вне отрезка).
    pub start: Option<u64>,
    /// Прибыль прежнего объёма на снимке (None — не считался или недопустим).
    pub first: Option<Decimal>,
    /// Насколько верх незакрытых участков выше порога закрытия без g; 0 — закрыто всё («доказано»).
    pub left: Decimal,
    /// Посчитано точек (без точек сверки) и касательных; точки, сверенные с верхом.
    pub evals: u32,
    pub lines: u32,
    pub seen: Vec<Seen>,
    pub broken: Option<Broken>,
    /// Почему остановились, не закрыв всё.
    pub stop: Option<String>,
}
