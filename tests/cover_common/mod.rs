//! Файл: tests/cover_common/mod.rs
//! Что делает: снимок записи CAKE (tests/sieve_common) для закрытия отрезка объёмов (решение 602): полный расчёт costs.rs
//! минус газ сценария и касательные стороны DEX по пулу V2.
//! Кто вызывает: tests/core_size_cover_602.rs.
//! От чего зависит: arb::core::{costs, size_cover}, quote/bound_dual.rs, tests/{sieve_common, size_common}.

use arb::core::costs;
use arb::core::dirctx::DirCtx;
use arb::core::size_cover::{Ground, Spot};
use arb::core::size_upper::Line;
use arb::venues::bsc_dex::quote::bound_dual::{Net, PoolIn};
use rust_decimal::Decimal;

use crate::sieve_common::{self, Src, Way};
use crate::size_common::{CAKE, Rec, USDT, d};

/// Снимок записи: полный расчёт и касательные пула V2.
pub struct Scene<'a> {
    pub cx: &'a DirCtx,
    pub src: Src<'a>,
    pub net: Option<Net>,
    pub gas: Decimal,
    pub free: bool,
    pub evals: u32,
}

#[async_trait::async_trait]
impl Ground for Scene<'_> {
    async fn point(&mut self, q: Decimal) -> Result<Option<Spot>, String> {
        self.evals += 1;
        let r = calc(self.cx, &self.src, self.gas, q).await;
        let kinds = vec![if self.net.is_some() { "v2" } else { "book" }];
        Ok(r.map(|(profit, pct)| Spot { profit, pct, kinds }))
    }

    async fn tangent(
        &mut self,
        x: Decimal,
        k: Decimal,
        want: Decimal,
    ) -> Result<Option<Line>, String> {
        let Some(net) = &self.net else {
            return Ok(None);
        };
        let t = net.line(&self.src.rec.ctx, x, k, want, d("0.0001"))?;
        Ok(Some(Line {
            slope: t.slope,
            add: t.add,
        }))
    }

    fn free(&self) -> bool {
        self.free
    }
}

/// Полный расчёт минус газ сценария: (прибыль, %).
pub async fn calc(
    cx: &DirCtx,
    src: &Src<'_>,
    gas: Decimal,
    q: Decimal,
) -> Option<(Decimal, Decimal)> {
    let c = costs::evaluate_with(cx, q, src).await.ok()?;
    let p = c.profit_usd - gas;
    Some((p, p / c.invested * Decimal::ONE_HUNDRED))
}

/// Пул V2 записи как сторона DEX направления; биржа ↔ биржа — None.
pub fn net(rec: &Rec, w: Way, gas: Decimal) -> Option<Net> {
    let sell = match w {
        Way::CexDex => true,
        Way::DexCex => false,
        Way::CexCex => return None,
    };
    let rho = sieve_common::dex_bound(rec, sell).rho;
    Some(Net {
        sell,
        coin: (CAKE, 18),
        cash: (USDT, 18),
        direct: vec![PoolIn {
            entry: rec.pool.clone(),
            gas,
        }],
        mids: vec![],
        price: if sell { rho } else { Decimal::ONE / rho },
    })
}
