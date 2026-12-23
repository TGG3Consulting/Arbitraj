//! Файл: core/size_cover_run.rs
//! Что делает: ход закрытия отрезка объёмов (решение 602; правила — шапка size_cover.rs): участки, касательные, точки.
//! Кто вызывает: core/size_check.rs (через size_cover::Run), тесты. От чего зависит: core/{size_cover, size_upper}.rs.
//! Настройки: нет.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::size_cover::{Broken, Cover, Goal, Ground};
use super::size_upper::{Top, Upper};

const BUSY: &str = "место нужно другим кандидатам";

/// Участок и его верх.
type Span = (Top, u64, u64);

/// Ход закрытия.
pub struct Run<'a, G: Ground> {
    pub ground: &'a mut G,
    pub up: &'a mut Upper,
    pub step: Decimal,
    pub goal: Goal,
    known: BTreeSet<u64>,
    out: Cover,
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
        }
    }

    fn qty(&self, n: u64) -> Decimal {
        Decimal::from(n) * self.step
    }

    fn closed(&self, t: &Top) -> bool {
        self.goal.closed(self.out.star, t)
    }

    /// Верх участка [a, b]; пока не закрыт — касательная в точке наибольшего верха. Стоп — закрыт, верх в точке касания
    /// остался выше порога (касательными не закрыть) или касательная ничего не дала. Ошибки: текст.
    async fn top(&mut self, a: u64, b: u64) -> Result<Top, String> {
        let (qa, qb) = (self.qty(a), self.qty(b));
        let pct = Some(self.goal.min_pct);
        let none = || "верх не вычисляется (переполнение)".to_string();
        let mut t = self.up.max(qa, qb, pct).ok_or_else(none)?;
        while !self.closed(&t) {
            let mut any = false;
            for i in 0..self.up.branches.len() {
                let Some((x, rest)) = self.up.branches[i].rest(t.q) else {
                    continue;
                };
                let k = self.up.branches[i].dex_k();
                if x <= Decimal::ZERO || k <= Decimal::ZERO {
                    continue;
                }
                if let Some(l) = self
                    .ground
                    .tangent(x, k, self.goal.enough(self.out.star) - rest)
                    .await?
                {
                    self.out.lines += 1;
                    self.up.branches[i].lines.push(l);
                    any = true;
                }
            }
            let at = self.up.at(t.q).ok_or_else(none)?.0;
            let next = self.up.max(qa, qb, pct).ok_or_else(none)?;
            let stuck = !any || at > self.goal.enough(self.out.star) || next.u >= t.u;
            t = next;
            if stuck {
                break;
            }
        }
        Ok(t)
    }

    /// Расчёт точки: сверка с верхом и лучший проходящий. Возвращает: прибыль. Ошибки: текст.
    async fn eval(&mut self, n: u64) -> Result<Option<Decimal>, String> {
        let q = self.qty(n);
        self.known.insert(n);
        self.out.evals += 1;
        let Some((profit, pct)) = self.ground.point(q).await? else {
            return Ok(None);
        };
        if let Some((upper, _)) = self.up.at(q) {
            self.out.checked += 1;
            if profit > upper && self.out.broken.is_none() {
                self.out.broken = Some(Broken { q, profit, upper });
            }
        }
        let g = &self.goal;
        let pass = profit >= g.min_usd && pct >= g.min_pct;
        if pass && self.out.star.is_none_or(|(_, p)| profit > p) {
            self.out.star = Some((n, profit));
        }
        Ok(Some(profit))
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
    /// нет) и признак «считать его, даже если всё закрыто» (сверка). Возвращает: Cover. Ошибок нет: сбой — в stop.
    pub async fn cover(mut self, (lo, hi): (u64, u64), start: Option<u64>, always: bool) -> Cover {
        let mut spans = Vec::new();
        let r = self.drive(&mut spans, (lo, hi), start, always).await;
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
