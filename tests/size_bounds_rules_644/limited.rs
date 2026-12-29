//! Файл: tests/size_bounds_rules_644/limited.rs
//! Что делает: записанный источник CAKE, у которого продажа на DEX ограничена сценарием: пул отдаёт не больше cap (глубина
//! меньше бюджета) или на объёмах из hole пути нет (немонотонный отказ сплита). Кто вызывает: tests/size_bounds_rules_644.rs.

use arb::core::convert::Rates;
use arb::core::costs::Source;
use arb::core::dirctx::DirCtx;
use arb::core::size::Fail;
use arb::core::types::{Cost, Direction, Quote};
use rust_decimal::Decimal;

use crate::cost_recording::Priced;

pub struct Limited<'a> {
    pub src: Priced<'a>,
    pub cap: Option<Decimal>,
    pub hole: Option<(Decimal, Decimal)>,
}

impl Source for Limited<'_> {
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        let mut q = self.src.quote(d, sell, qty).await?;
        if sell {
            if self.hole.is_some_and(|(a, b)| a <= qty && qty <= b) {
                return Err(Fail::TooLarge(format!("bsc_dex: пути на {qty} нет")));
            }
            q.fillable_qty = self.cap.map_or(qty, |c| qty.min(c));
        }
        Ok(q)
    }

    fn worst(
        &self,
        d: &Direction,
        sell: bool,
        qty: Decimal,
        avg: Decimal,
    ) -> Result<arb::core::types::OwnPx, Fail> {
        self.src.worst(d, sell, qty, avg)
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.src.withdraw(cx, amount).await
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.src.ret(cx, amount).await
    }

    async fn rates(
        &self,
        cx: &DirCtx,
        coin: &str,
        price: Decimal,
        must: &[Cost],
    ) -> Result<Rates, Fail> {
        self.src.rates(cx, coin, price, must).await
    }
}
