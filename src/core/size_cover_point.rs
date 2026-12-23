//! Файл: core/size_cover_point.rs
//! Что делает: верх участка с касательными стороны DEX и расчёт точки со сверкой «расчёт ≤ верха» (решение 602; ход —
//! size_cover_run.rs, правила — шапка size_cover.rs).
//! Кто вызывает: core/size_cover_run.rs. От чего зависит: core/{size_cover, size_upper}.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::size_cover::{Broken, Ground, Seen};
use super::size_cover_run::Run;
use super::size_upper::Top;

impl<G: Ground> Run<'_, G> {
    /// Касательные всех ветвей в точке q: верх там — не выше `want`, если это возможно. Возвращает: добавлена ли хоть одна
    /// (место нужно другим — нет). Ошибки: текст.
    async fn touch(&mut self, q: Decimal, want: Decimal) -> Result<bool, String> {
        let mut any = false;
        for i in 0..self.up.branches.len() {
            let Some((x, rest)) = self.up.branches[i].rest(q) else {
                continue;
            };
            let k = self.up.branches[i].dex_k();
            if x <= Decimal::ZERO || k <= Decimal::ZERO {
                continue;
            }
            // Р2: свободное место — и перед каждой касательной.
            if !self.ground.free() {
                return Ok(any);
            }
            if let Some(l) = self.ground.tangent(x, k, want - rest).await? {
                self.out.lines += 1;
                self.up.branches[i].lines.push(l);
                any = true;
            }
        }
        Ok(any)
    }

    /// Верх участка [a, b]; пока не закрыт — касательная в точке наибольшего верха. Стоп — закрыт, верх в точке касания
    /// остался выше порога (касательными не закрыть) или касательная ничего не дала. Ошибки: текст.
    pub(super) async fn top(&mut self, a: u64, b: u64) -> Result<Top, String> {
        let (qa, qb) = (self.qty(a), self.qty(b));
        let pct = Some(self.goal.min_pct);
        let none = || "верх не вычисляется (переполнение)".to_string();
        let mut t = self.up.max(qa, qb, pct).ok_or_else(none)?;
        while !self.closed(&t) {
            let enough = self.goal.enough(self.out.star);
            let any = self.touch(t.q, enough).await?;
            let at = self.up.at(t.q).ok_or_else(none)?.0;
            let next = self.up.max(qa, qb, pct).ok_or_else(none)?;
            let stuck = !any || at > enough || next.u >= t.u;
            t = next;
            if stuck {
                break;
            }
        }
        Ok(t)
    }

    /// Расчёт точки: сверка с верхом (при сверке — ещё с касательной здесь) и лучший проходящий. Возвращает: прибыль.
    /// Ошибки: текст.
    pub(super) async fn eval(&mut self, n: u64) -> Result<Option<Decimal>, String> {
        let q = self.qty(n);
        self.known.insert(n);
        self.out.evals += 1;
        let Some(spot) = self.ground.point(q).await? else {
            return Ok(None);
        };
        let profit = spot.profit;
        if self.audit {
            // Касательная не вышла (нет места) — сверка с верхом, какой есть.
            let _ = self.touch(q, profit).await;
        }
        let pass = profit >= self.goal.min_usd && spot.pct >= self.goal.min_pct;
        if let Some((upper, _)) = self.up.at(q) {
            if profit > upper && self.out.broken.is_none() {
                self.out.broken = Some(Broken { q, profit, upper });
            }
            self.out.seen.push(Seen {
                n,
                spot,
                upper,
                pass,
            });
        }
        if pass && self.out.star.is_none_or(|(_, p)| profit > p) {
            self.out.star = Some((n, profit));
        }
        Ok(Some(profit))
    }
}
