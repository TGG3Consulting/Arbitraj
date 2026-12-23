//! Файл: core/size_upper.rs
//! Что делает: доказанный верх прибыли U(q) на снимке (решение 602, t159 рев.1; доказательство — docs/notes/
//! t159-bound-rev1-2026-12-23.md): U = min(U₁, U₂),
//! - U₁ — решение 372 (bound.rs): keep·R − r_B·R − (1 + r_A)·C − F;
//! - U₂ — доля закрытия d (DirCtx.closure_share): max(0, 1 − d − r_B)·R − (1 − d + r_A)·C − F: запас расчёта ≥ d·(R − C)
//!   (reserve.rs amount). Только при 0 ≤ d ≤ 1 и keep ≤ 1 (Р4 критики);
//! - газ стороны DEX — внутри прямых ветви (size_branch.rs): первая — верх курса ρ с наименьшим газом обмена, остальные
//!   — касательные адаптера (gateway/frozen.rs upper).
//!
//! Обе ветви кусочно-линейны ⇒ наибольшее на отрезке — в концах, изломах и пересечениях прямых и ветвей. Запас
//! округления — как у bound.rs u_at.
//! Кто вызывает: core/sieve_more.rs, core/size_topup.rs, тесты.
//! От чего зависит: core/size_branch.rs, core/bound.rs, core/dirctx.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::bound::{Bound, Sell};
use super::dirctx::DirCtx;
use super::size_branch::guard;
pub use super::size_branch::{Branch, Line, dex_sell};

/// Верх направления.
#[derive(Debug, Clone)]
pub struct Upper {
    pub branches: Vec<Branch>,
}

/// Наибольшее верха на отрезке.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Top {
    /// Наибольшее U и объём, где оно достигнуто.
    pub u: Decimal,
    pub q: Decimal,
    /// Наибольшее V = U − порог%·вложение (None — порога % нет).
    pub v: Option<Decimal>,
}

impl Upper {
    /// Что делает: верх из границы 372, доли закрытия и наименьшего газа обмена DEX. Принимает: границу (bound_in.rs
    /// assemble), контекст, газ в валюте сети (≥ 0; 0 — не вычитается). Возвращает: верх; None — переполнение.
    pub fn new(bound: Bound, cx: &DirCtx, gas: Decimal) -> Option<Self> {
        let r_b = match &bound.sell {
            Sell::Book { fee_quote, .. } => *fee_quote,
            Sell::Dex { .. } => Decimal::ZERO,
        };
        let one = Decimal::ONE;
        let keep_ok = cx.keep.is_some_and(|k| k <= one);
        let second = cx
            .closure_share
            .filter(|d| keep_ok && !d.is_sign_negative() && *d <= one)
            .map(|d| Branch {
                bound: Bound {
                    kappa: (one - d - r_b).max(Decimal::ZERO),
                    ..bound.clone()
                },
                cost_k: one - d,
                lines: vec![],
            });
        let first = Branch {
            bound,
            cost_k: one,
            lines: vec![],
        };
        let mut branches: Vec<Branch> = std::iter::once(first).chain(second).collect();
        for b in &mut branches {
            if dex_sell(&b.bound).is_some() {
                b.lines.push(b.rho_line(gas.max(Decimal::ZERO))?);
            }
        }
        Some(Self { branches })
    }

    /// U(q) — наименьшая из ветвей — и нижняя граница вложения. None — переполнение.
    pub fn at(&self, q: Decimal) -> Option<(Decimal, Decimal)> {
        let mut out: Option<(Decimal, Decimal)> = None;
        for b in &self.branches {
            let (u, c) = b.at(q)?;
            out = Some(out.map_or((u, c), |o| (o.0.min(u), o.1.max(c))));
        }
        out
    }

    /// Верх объёма покупки, до которого граница смотрит (глубина стакана). None — как у bound_best.rs kinks.
    pub fn q_hi(&self) -> Option<Decimal> {
        self.branches.first()?.bound.kinks().map(|k| k.1)
    }

    /// Что делает: наибольшие U и V на [a, b] (см. шапку). Принимает: концы, порог % (None или < 0 — без V).
    /// Возвращает: Top; None — посчитать нельзя (переполнение, приход не обратить).
    pub fn max(&self, a: Decimal, b: Decimal, min_pct: Option<Decimal>) -> Option<Top> {
        let mut pts = vec![a, b];
        pts.extend(self.branches.first()?.bound.kinks()?.0);
        for br in &self.branches {
            br.crossings(&mut pts)?;
        }
        pts.retain(|q| *q >= a && *q <= b);
        pts.sort_unstable();
        pts.dedup();
        // Пересечения ветвей: между соседними изломами обе линейны.
        if let [x, y] = self.branches.as_slice() {
            let mut more = Vec::new();
            for w in pts.windows(2) {
                let d0 = x.at(w[0])?.0.checked_sub(y.at(w[0])?.0)?;
                let d1 = x.at(w[1])?.0.checked_sub(y.at(w[1])?.0)?;
                if d0.is_zero() || d1.is_zero() || d0.is_sign_negative() == d1.is_sign_negative() {
                    continue;
                }
                let part = d0.checked_div(d0.checked_sub(d1)?)?;
                more.push(w[0].checked_add(w[1].checked_sub(w[0])?.checked_mul(part)?)?);
            }
            pts.extend(more);
        }
        let pct = min_pct.filter(|p| !p.is_sign_negative());
        let mut top: Option<Top> = None;
        let mut size = Decimal::ZERO;
        for q in pts {
            let (u, c) = self.at(q)?;
            size = size.max(c.abs().checked_add(u.abs())?);
            let v = match pct {
                Some(p) => {
                    Some(u.checked_sub(c.checked_mul(p)?.checked_div(Decimal::ONE_HUNDRED)?)?)
                }
                None => None,
            };
            top = Some(match top {
                None => Top { u, q, v },
                Some(t) => Top {
                    u: t.u.max(u),
                    q: if u > t.u { q } else { t.q },
                    v: t.v.zip(v).map(|(a, b)| a.max(b)),
                },
            });
        }
        // Запас на округление внутри отрезка — по наибольшей из сумм его точек (В4 критики).
        let g = size.checked_mul(guard())?;
        let t = top?;
        Some(Top {
            u: t.u.checked_add(g)?,
            v: match t.v {
                Some(v) => Some(v.checked_add(g)?),
                None => None,
            },
            ..t
        })
    }
}

impl Top {
    /// Что делает: доказано ли, что на отрезке нет объёма, проходящего оба порога. Принимает: порог прибыли. Ошибок нет.
    pub fn fails(&self, min_usd: Decimal) -> bool {
        self.u < min_usd || self.v.is_some_and(|v| v < Decimal::ZERO)
    }
}
