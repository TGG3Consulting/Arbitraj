//! Файл: venues/kucoin/band.rs
//! Что делает: решение 688 у KuCoin — то, что нужно venues/band_sell.rs после отказа 102429 «User price is below the protection
//! price» (https://www.kucoin.com/docs-new/error-code/spot): свежий порог защиты и правила пары. Порог — тот же, что поднимает цену
//! ДО ордера (решение 662, order_rules.rs protect): лучший покупатель × (1 − priceLimitRate), стакан из памяти, запросов нет.
//! Отклонённой считается цена, которая реально ушла (после подъёма 662), а не худшая цена ядра.
//! Кто вызывает: mod.rs trade.
//! От чего зависит: order_rules.rs (protect, protected, check_rules), book.rs, symbols.rs, venues/{band_price,market_cap}.rs.
//! Настройки: venue.order_time_in_force [kucoin].

use std::sync::{Arc, Mutex, PoisonError};

use rust_decimal::Decimal;

use super::Kucoin;
use super::order_rules::{self, Prepared};
use crate::core::types::{Pair as On, Side, TradeRequest};
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBand;
use crate::venues::band_price::{Pair, is_ioc, tick_up};
use crate::venues::market_cap::{self, Top};

/// Цена последнего отправленного ордера этого вызова trade.
pub(super) type Sent = Arc<Mutex<Decimal>>;

/// Запоминает отправленную цену. Ошибок нет.
pub(super) fn put(sent: &Sent, price: Decimal) {
    *sent.lock().unwrap_or_else(PoisonError::into_inner) = price;
}

impl Kucoin {
    /// Решение 662: ордер продажи с ценой не глубже порога защиты (стакан из памяти, без запроса) и строка журнала. None —
    /// покупка или цена не глубже порога. Ошибки: пары нет, правила ордера.
    pub(super) async fn raised(&self, req: &TradeRequest) -> GatewayResult<Option<(Prepared, String)>> {
        if req.side != Side::Sell {
            return Ok(None);
        }
        let top = self.top(&On::new(req.asset.clone(), req.cash.clone()))?;
        order_rules::protected(&self.ctx, &self.symbols, req, top).await
    }

    /// Порог защиты сейчас — нижний предел продажи. None — доли или свежего стакана нет. Ошибки: пары нет.
    pub(super) fn protection(&self, asset: &On) -> GatewayResult<Option<PriceBand>> {
        let rate = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.price_limit_rate;
        let floor = order_rules::protect(rate, self.top(asset)?.bid, Decimal::ZERO);
        Ok((floor > Decimal::ZERO).then(|| PriceBand {
            sell_min: Some(floor),
            note: "KuCoin: лучший покупатель × (1 − priceLimitRate)".into(),
            ..PriceBand::default()
        }))
    }

    /// Правила пары для подбора цены — те же check_rules, что у ордера; цена не ниже уже отправленной `sent`. Зовётся только
    /// после отказа биржи. None — пары или срока действия ордера нет. Ошибок нет.
    pub(super) fn band_pair(&self, asset: &On, sent: Sent) -> Option<Pair> {
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash()).ok()?;
        let tif = self.ctx.text("venue.order_time_in_force").ok()?;
        let tick = tick_up(r.tick_size);
        Some(Pair {
            ioc: is_ioc(&tif),
            up: Box::new(move |v| tick(v.max(*sent.lock().unwrap_or_else(PoisonError::into_inner)))),
            step: r.step_size,
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p, &tif).is_ok()),
        })
    }

    /// Лучшие цены стакана из памяти для продажи (устарел — пусто). Ошибки: пары нет.
    fn top(&self, asset: &On) -> GatewayResult<Top> {
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        let book = self.books.freeze(&self.ctx, &self.fees, &symbol, asset, Side::Sell);
        Ok(market_cap::top(book))
    }
}
