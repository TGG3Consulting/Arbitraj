//! Файл: venues/bsc_dex/quote/after.rs
//! Что делает: решение 594 — котировка продажи после своих идущих продаж ДРУГИХ монет через те же пулы (контракт
//! quote_after). Чистый счёт на одном снимке пулов памяти: P0 — выход нашего маршрута на пулах как есть, P1 — тот же
//! счёт после чужих продаж (по порядку списка); k = min(1, P1 / P0), средняя цена × k. Количество, затраты и маршрут —
//! прежние: k не лучше 1, поэтому цена не лучше сегодняшней ни при какой неточности вида пула.
//! Своя монета сюда не входит (ядро исключает её по ключу): её сдвиг уже в котировке (решения 394, 464), в P0 и P1 её
//! монет впереди нет — двойного учёта нет.
//! Чужая сделка, чей маршрут не восстановить по памяти (пула нет, decimals неизвестны, цепочка токенов не сходится), не
//! учитывается; свой маршрут не восстановить — котировка без изменений.
//! Кто вызывает: venue.rs (контракт quote_after).
//! От чего зависит: quote/after_book.rs (обмен в пуле после прошлых), quote/graph_legs.rs (hop_side), quote/select.rs
//! (допуск: налог, крючок), quote/pool_tax.rs, quote/direct.rs (taxes), pools/registry.rs, tokens.rs, num.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::{Asset, DexRoute, PoolRef, Quote, Side, TokenTaxes};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::quote_ahead::AheadSell;

use super::super::num;
use super::super::pools::registry::Entry;
use super::super::pools::v4_native_gate::Gate;
use super::Quoting;
use super::after_book::{Book, Pair, Step};
use super::route_calc::keep;
use super::{graph_legs, pool_tax, select};

/// Доля маршрута: пулы по порядку и сумма, доходящая до первого (после налога продажи).
struct Share {
    steps: Vec<Step>,
    amount: U256,
}

/// Снимок пулов одного расчёта: одна запись на пул для своего и чужих маршрутов.
type Snap = HashMap<PoolRef, Arc<Entry>>;

impl Quoting {
    /// Что делает: котировка `q` после продаж `ahead` (шапка). Принимает: котировку продажи с маршрутом, продажи по
    /// порядку. Возвращает: ту же котировку со средней ценой × k; нет маршрута, общих пулов или данных — без изменений.
    /// Ошибки: NoRoute — после чужих продаж наш обмен не исполним целиком (gateway/quote_ahead.rs EDGE, SHORT).
    pub fn after(&self, q: &Quote, ahead: &[AheadSell]) -> GatewayResult<Quote> {
        let k = match self.after_outputs(q, ahead)? {
            Some((before, after)) if before > Decimal::ZERO && after < before => after / before,
            _ => return Ok(q.clone()),
        };
        Ok(Quote {
            avg_price: q.avg_price * k,
            ..q.clone()
        })
    }

    /// Что делает: выход нашего маршрута до (P0) и после (P1) чужих продаж, в расчётной монете. Принимает: как after.
    /// Возвращает: пару; None — считать нечего (не продажа, нет маршрута, общих пулов или данных). Ошибки: как after.
    pub fn after_outputs(
        &self,
        q: &Quote,
        ahead: &[AheadSell],
    ) -> GatewayResult<Option<(Decimal, Decimal)>> {
        let Some(route) = q.route.as_ref() else {
            return Ok(None);
        };
        if q.side != Side::Sell || q.fillable_qty <= Decimal::ZERO || ahead.is_empty() {
            return Ok(None);
        }
        let mut snap = Snap::new();
        let Some(mine) = self.shares(&mut snap, &q.asset, q.fillable_qty, route) else {
            return Ok(None);
        };
        let ours: Vec<Pair> = mine.iter().flat_map(|s| s.steps.iter().map(Step::pair)).collect();
        let mut book = Book::default();
        for a in ahead {
            let theirs = self.shares(&mut snap, &a.asset, a.qty, &a.route);
            for s in theirs.iter().flatten() {
                let mut x = s.amount;
                for step in &s.steps {
                    x = book.foreign(&self.ctx, step, x, &ours);
                }
            }
        }
        if !ours.iter().any(|p| book.touches(p)) {
            return Ok(None);
        }
        // P0 не считается — пулы сдвинулись с момента котировки: сдвига не знаем, котировка прежняя.
        let Ok(before) = self.outputs(&mine, &mut Book::default()) else {
            return Ok(None);
        };
        let after = self.outputs(&mine, &mut book).map_err(|e| {
            let ids: Vec<&str> = ahead.iter().map(|a| a.deal.as_str()).collect();
            let text = format!("после своих идущих продаж ({}): {}", ids.join(", "), e.message);
            self.ctx.err(ErrorCode::NoRoute, text)
        })?;
        Ok(Some((before, after)))
    }

    /// Выход всех долей по порядку на книге `book`, в единицах расчётной монеты. Ошибки: NoRoute (обмен не исполним).
    fn outputs(&self, shares: &[Share], book: &mut Book) -> GatewayResult<Decimal> {
        let mut sum = Decimal::ZERO;
        for s in shares {
            let mut x = s.amount;
            for step in &s.steps {
                x = book.ours(&self.ctx, step, x)?;
            }
            let dec = s.steps.last().map_or(0, |l| l.dec_out);
            sum += num::to_decimal(x, dec)
                .ok_or_else(|| self.ctx.err(ErrorCode::NoRoute, "выход вне диапазона чисел"))?;
        }
        Ok(sum)
    }

    /// Доли маршрута продажи по памяти: пул, направление, decimals, допуск; сумма доли — по доле входа, последняя —
    /// остаток (как исполнение, exec/dry_paths.rs). None — маршрут не восстановить. Ошибок нет.
    fn shares(&self, snap: &mut Snap, a: &Asset, qty: Decimal, r: &DexRoute) -> Option<Vec<Share>> {
        let coin = a.contract?;
        let usdt = self.tokens.usdt(&self.ctx).ok()?;
        let usdt_dec = self.tokens.decimals_known(usdt)?;
        let zero = TokenTaxes {
            buy_pct: Decimal::ZERO,
            sell_pct: Decimal::ZERO,
            transfer_pct: Decimal::ZERO,
        };
        let taxes = super::direct::taxes(self, a).unwrap_or(zero);
        let total: Decimal = r.legs.iter().map(|l| l.share).sum();
        if total <= Decimal::ZERO {
            return None;
        }
        let mut left = qty;
        let mut out = Vec::with_capacity(r.legs.len());
        for (i, leg) in r.legs.iter().enumerate() {
            let part = if i + 1 == r.legs.len() {
                left
            } else {
                (qty * leg.share / total).min(left)
            };
            left -= part;
            let (mut token, mut tax) = (coin, Decimal::ONE);
            let mut steps: Vec<Step> = Vec::with_capacity(leg.hops.len());
            for h in &leg.hops {
                let e = match snap.get(&h.pool) {
                    Some(e) => e.clone(),
                    None => {
                        let e = self.reg.entry(&h.pool)?;
                        snap.insert(h.pool.clone(), e.clone());
                        e
                    }
                };
                let side = graph_legs::hop_side(&e, token)?;
                let to = if side == Side::Sell { e.usdt } else { e.coin };
                // Пул сейчас не допущен (пауза, проверка) — считаем без налога и крючка: у P0 и P1 одно и то же.
                let usable = select::usable_via(self, &e, side, usdt_dec, Gate::Exec).ok(); // 584: как exec/live.rs
                if steps.is_empty()
                    && let Some(u) = &usable
                {
                    tax = keep(pool_tax::step_pct(&e, u, coin, Side::Sell, &taxes));
                }
                steps.push(Step {
                    dec_in: self.tokens.decimals_known(token)?,
                    dec_out: self.tokens.decimals_known(to)?,
                    entry: e,
                    token_in: token,
                    token_out: to,
                    usable,
                });
                token = to;
            }
            let dec = steps.first()?.dec_in;
            out.push(Share {
                amount: num::to_units(part * tax, dec)?,
                steps,
            });
        }
        Some(out)
    }
}
