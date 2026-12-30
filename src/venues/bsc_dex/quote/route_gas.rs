//! Файл: venues/bsc_dex/quote/route_gas.rs
//! Что делает: газ пути графа в USDT для ВЫБОРА маршрута (решение 122, часть R1, как `gasInclude` у KyberSwap):
//! газ пути = сумма газа обмена каждого его пула (замер пробным обменом своей стороны пула — quote/select.rs Usable.gas,
//! check/state.rs) × текущая цена газа (quote/gas.rs — та же цена, что у котировки и отправки); BNB газа (= WBNB 1:1)
//! переводится в USDT продажей этой суммы в лучший достоверный пул «WBNB — USDT» реестра нашей математикой
//! (quote/rate.rs). Пулы «WBNB — USDT» берутся из реестра один раз на котировку (решение 129: раньше — копия этих пулов
//! с картами тиков на каждый путь графа). Сплит (quote/graph_split.rs) вычитает газ из прироста новой доли: доля/путь берётся по ЧИСТОМУ
//! выходу. Сама затрата газа в котировке по-прежнему считается отдельно (quote/steps.rs) — здесь только выбор.
//! Кто вызывает: quote/graph_split.rs (через quote/graph_route.rs).
//! От чего зависит: quote/rate.rs, quote/route_calc.rs (Leg), pools/registry.rs, num.rs, ctx.rs.
//! Настройки: dex.route_gas_aware [bsc_dex] (да/нет, необязательная: не задана или «нет» — сплит без учёта газа, как
//! до решения 122); dex.native_wrapped [bsc_dex] — адрес WBNB для перевода газа в USDT.

use std::sync::Arc;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::super::pools::registry::{Entry, Registry};
use super::rate;
use super::route_calc::Leg;

/// Включён ли учёт газа при выборе маршрута (dex.route_gas_aware = да). Не задана / «нет» / не читается — нет
/// (настройка необязательная, поведение как до решения 122). Ошибок нет.
pub fn enabled(ctx: &Ctx) -> bool {
    ctx.flag("dex.route_gas_aware").ok() == Some(true)
}

/// Перевод газа в USDT для одной котировки: цена газа, USDT, WBNB, decimals USDT.
pub struct GasUsdt<'a> {
    pub ctx: &'a Ctx,
    pub reg: &'a Registry,
    pub usdt: Address,
    pub usdt_dec: u8,
    pub wbnb: Address,
    pub gas_wei: U256,
    /// Пулы «WBNB — USDT» на момент котировки (решение 129); у USDT = WBNB — пусто. Решение 410 (t195): `Arc` записей
    /// реестра (pair_arcs), не копии — перевод живёт одну котировку.
    pub pools: Vec<Arc<Entry>>,
    /// Решение 770: продажа за валюту R без пулов «WBNB — R»: пулы «R — расчётная монета», газ переводится через неё. None — прямой перевод.
    pub hub: Option<Vec<Arc<Entry>>>,
}

impl<'a> GasUsdt<'a> {
    /// Готовит перевод. Принимает: окружение, реестр, USDT и его decimals, цену газа (wei).
    /// Ошибки: NotConfigured — dex.native_wrapped (обёртка нативной монеты) не задан: газ в расчётной монете не перевести.
    pub fn new(
        ctx: &'a Ctx,
        reg: &'a Registry,
        (usdt, usdt_dec): (Address, u8),
        gas_wei: U256,
    ) -> GatewayResult<Self> {
        let wbnb = ctx.addr("dex.native_wrapped").map_err(|_| {
            ctx.not_set(
                "dex.native_wrapped",
                format!(
                    "dex.route_gas_aware = да: нужен адрес обёртки нативной монеты (dex.native_wrapped), чтобы перевести газ пути в {}",
                    super::super::place_label::quote(ctx)
                ),
            )
        })?;
        let pools = if wbnb == usdt {
            Vec::new()
        } else {
            reg.pair_arcs(wbnb, usdt)
        };
        Ok(Self {
            ctx,
            reg,
            usdt,
            usdt_dec,
            wbnb,
            gas_wei,
            pools,
            hub: None,
        })
    }

    /// Решение 770: у валюты продажи R пулов с обёрткой обычно нет — газ идёт в R через расчётную монету площадки `home`. Продажа за неё саму — без
    /// изменений. Ошибок нет.
    pub fn through(mut self, home: &super::super::tokens::Tokens) -> Self {
        if let Ok(d) = home.usdt(self.ctx)
            && d != self.usdt
            && self.pools.is_empty()
        {
            self.pools = self.reg.pair_arcs(self.wbnb, d);
            self.hub = Some(rate::bridge_pools(self.reg, self.usdt, d));
        }
        self
    }

    /// Решение 770: пул «обёртка — валюта сделки» записан её стороной, а прямого и пути через расчётную монету нет, — берётся он. `any` — так бывает у этой
    /// сделки (venue_convert.rs any_side); у прочих — без изменений. Ошибок нет.
    pub fn turned(mut self, any: bool) -> Self {
        if any && self.pools.is_empty() && self.wbnb != self.usdt {
            self.pools = self.reg.pair_arcs(self.usdt, self.wbnb);
        }
        self
    }

    /// Газ пути в USDT. Принимает: ноги пути (у каждой — газ обмена своей стороны пула). Возвращает: USDT.
    /// Ошибки: NoRoute — нет достоверного пула «WBNB — USDT» (rate.rs); BadResponse — сумма не помещается в число.
    pub fn path(&self, legs: &[Leg]) -> GatewayResult<Decimal> {
        self.path_with(legs, None)
    }

    /// Для сравнения долей одного свопа учитывается переменная плата оператора. Фиксированные расходы входят в общий план один раз.
    pub fn path_with(
        &self,
        legs: &[Leg],
        gas: Option<&super::gas::GasPrice>,
    ) -> GatewayResult<Decimal> {
        let units: u64 = legs.iter().map(|l| super::step_gas::units(&l.entry, &l.usable, l.token_in, None)).sum();
        let extra = match gas {
            Some(g) => g
                .extra(self.ctx, units, 1)?
                .saturating_sub(g.extra(self.ctx, 0, 1)?),
            None => U256::ZERO,
        };
        let wei = self
            .gas_wei
            .saturating_mul(U256::from(units))
            .saturating_add(extra);
        if wei.is_zero() {
            return Ok(Decimal::ZERO);
        }
        // BNB газа = WBNB 1:1 (18 знаков, num::BNB_DECIMALS): продаём эту сумму WBNB в пул «WBNB — USDT».
        let got = if self.wbnb == self.usdt {
            wei
        } else {
            let out = rate::best_in(self.ctx, &self.pools, self.wbnb, self.wbnb, wei)?;
            match self.hub.as_deref() {
                None => out,
                Some(all) => {
                    // Пулов «R — расчётная монета» нет — ошибка best_in, а не сумма в чужой валюте.
                    let d = all.first().map_or(self.usdt, |e| if e.coin == self.usdt { e.usdt } else { e.coin });
                    rate::best_in(self.ctx, all, self.usdt, d, out)?
                }
            }
        };
        num::to_decimal(got, self.usdt_dec).ok_or_else(|| {
            self.ctx.err(
                ErrorCode::BadResponse,
                format!(
                    "газ пути {got} (единиц {}) не переводится в число",
                    super::super::place_label::quote(self.ctx)
                ),
            )
        })
    }
}
