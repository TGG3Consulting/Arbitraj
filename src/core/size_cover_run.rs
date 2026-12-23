//! Файл: core/size_cover_run.rs
//! Что делает: ход закрытия отрезка объёмов (решение 602; правила — шапка size_cover.rs): участки; верх участка и
//! расчёт точки — size_cover_point.rs.
//! Кто вызывает: core/size_check.rs (через size_cover::Run), тесты. От чего зависит: core/{size_cover, size_cover_point, size_upper}.rs.
//! Настройки: нет.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::size_cover::{Cover, Goal, Ground};
use super::size_upper::{Top, Upper};

pub(super) const BUSY: &str = "место нужно другим кандидатам";

/// Участок и его верх.
type Span = (Top, u64, u64);

/// Ход закрытия.
pub struct Run<'a, G: Ground> {
    pub ground: &'a mut G,
    pub up: &'a mut Upper,
    pub step: Decimal,
    pub goal: Goal,
    pub(super) known: BTreeSet<u64>,
    pub(super) out: Cover,
    /// Сверка: в каждой посчитанной точке — ещё касательная (верх там самый тесный).
    pub(super) audit: bool,
}

impl<'a, G: Ground> Run<'a, G> {
    /// Принимает: снимок, верх (касательные добавляются в него), шаг количества, цель. Ошибок нет.
    pub fn new(ground: &'a mut G, up: &'a mut Upper, step: Decimal, goal: Goal) -> Self {
        Self {
            ground,
            up,
            step,
            goal,
            known: BTreeSet::new(),
            out: Cover::default(),
            audit: false,
        }
    }

    pub(super) fn qty(&self, n: u64) -> Decimal {
        Decimal::from(n) * self.step
    }

    pub(super) fn closed(&self, t: &Top) -> bool {
        self.goal.closed(self.out.star, t)
    }

    /// Кладёт участок, если он не закрыт (участок в один шаг с посчитанными концами закрыт). Ошибки: текст.
    async fn push(&mut self, spans: &mut Vec<Span>, a: u64, b: u64) -> Result<(), String> {
        let ends = self.known.contains(&a) && self.known.contains(&b);
        if a > b || (b - a <= 1 && ends) {
            return Ok(());
        }
        let t = self.top(a, b).await?;
        if !self.closed(&t) {
            spans.push((t, a, b));
        }
        Ok(())
    }

    /// Что делает: закрытие [lo, hi] (см. шапку). Принимает: концы в шагах, объём прежнего подбора (первый расчёт; None —
    /// нет) и шаги сверки: не пусто — прежний объём считается, даже если всё закрыто, а эти шаги — сверх предела N.
    /// Возвращает: Cover. Ошибок нет: сбой — в stop.
    pub async fn cover(mut self, (lo, hi): (u64, u64), start: Option<u64>, extra: &[u64]) -> Cover {
        let mut spans = Vec::new();
        self.audit = !extra.is_empty();
        self.out.lo = lo;
        self.out.start = start.filter(|n| (lo..=hi).contains(n));
        let r = self.drive(&mut spans, (lo, hi), start, self.audit).await;
        let evals = self.out.evals;
        for n in extra.iter().filter(|n| (lo..=hi).contains(*n)) {
            // Место занято или расчёт невозможен — сверка кончается; итог закрытия от неё не зависит.
            if !self.known.contains(n) && (!self.ground.free() || self.eval(*n).await.is_err()) {
                break;
            }
        }
        self.out.evals = evals;
        let base = self.out.star.map_or(self.goal.min_usd, |s| s.1);
        let open = spans
            .iter()
            .filter(|s| !self.closed(&s.0))
            .map(|s| s.0.u - base)
            .max();
        self.out.left = open.unwrap_or_default().max(Decimal::ZERO);
        if let Err(e) = r {
            self.out.stop = Some(e);
        }
        self.out
    }

    /// Ход cover. Ошибки: причина остановки до полного закрытия.
    async fn drive(
        &mut self,
        spans: &mut Vec<Span>,
        (lo, hi): (u64, u64),
        start: Option<u64>,
        always: bool,
    ) -> Result<(), String> {
        self.push(spans, lo, hi).await?;
        if spans.is_empty() && !always {
            return Ok(());
        }
        if let Some(n) = start.filter(|n| (lo..=hi).contains(n)) {
            if !self.ground.free() {
                return Err(BUSY.into());
            }
            self.out.first = self.eval(n).await?;
            spans.clear();
            self.push(spans, lo, n).await?;
            self.push(spans, n, hi).await?;
        }
        loop {
            spans.retain(|s| !self.closed(&s.0));
            let Some(i) =
                (0..spans.len()).max_by_key(|&i| (spans[i].0.u, std::cmp::Reverse(spans[i].1)))
            else {
                return Ok(());
            };
            if self.out.evals >= self.goal.extra {
                return Err("предел size.bound_extra_evals".into());
            }
            if !self.ground.free() {
                return Err(BUSY.into());
            }
            let (t, a, b) = spans.swap_remove(i);
            let keep = (t, a, b);
            let n = self.pick(&t, a, b);
            if let Err(e) = self.eval(n).await {
                spans.push(keep);
                return Err(e);
            }
            self.push(spans, a, n).await?;
            self.push(spans, n, b).await?;
        }
    }

    /// Точка расчёта в участке: шаг наибольшего верха, если он внутри и не посчитан; иначе середина; узкий участок —
    /// непосчитанный конец. Ошибок нет.
    fn pick(&self, t: &Top, a: u64, b: u64) -> u64 {
        let new = |n: &u64| !self.known.contains(n);
        let at = (t.q / self.step)
            .floor()
            .to_u64()
            .filter(|n| (a..=b).contains(n));
        at.filter(new)
            .or(Some(a + (b - a) / 2).filter(new))
            .or(Some(a).filter(new))
            .unwrap_or(b)
    }
}
