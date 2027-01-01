//! Файл: tests/deod_661_common/shop.rs
//! Что делает: площадка стенда решения 661 на записанных стаканах (контракт шлюза — venue.rs). Стакан — из записи BingX (или задан
//! тестом); ответ на ордер СОСТАВЛЕН ПО ФОРМАТУ контракта (живых ответов DEOD в записи нет): количество и средняя
//! считаются по этому же стакану (лимитный IOC — уровни не хуже цены заявки, рыночный — любые), отказы — записанные
//! тексты через настоящий разбор адаптера BingX (venues/bingx/errors.rs). Решений бота здесь нет.
//! Кто вызывает: tests/deod_661_common/venue.rs, start.rs.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use arb::core::types::*;
use arb::gateway::contract::VenueKind;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::frozen::{BookFee, FrozenBook};
use chrono::Utc;
use rust_decimal::Decimal;

use super::refusal;

pub type Bids = Vec<PriceLevel>;

/// Ответ на один ордер.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Исполнить по стакану.
    Fill,
    /// Исполнить по стакану не больше этого количества.
    Upto(&'static str),
    /// IOC снят без исполнения.
    Empty,
    /// Отказ BingX: запись errors.json (price, volume).
    Refuse(&'static str),
    /// Мало средств (код 100202).
    Short,
    /// Ответа нет — исход неизвестен.
    Lost,
}

/// Состояние площадки.
pub struct State {
    pub id: &'static str,
    pub kind: VenueKind,
    /// Стакан сейчас.
    pub bids: Mutex<Bids>,
    /// Стаканы, которые придут после каждого следующего ордера.
    pub after_order: Mutex<VecDeque<Bids>>,
    /// Стаканы, которые придут после каждой следующей котировки.
    pub after_quote: Mutex<VecDeque<Bids>>,
    pub replies: Mutex<VecDeque<Reply>>,
    /// Ордера: (запрос, рыночный ли).
    pub orders: Mutex<Vec<(TradeRequest, bool)>>,
    /// Сколько котировок (снимков стакана) взято.
    pub quotes: Mutex<usize>,
    /// Валюта пары площадки: в ней комиссия.
    pub cur: Mutex<&'static str>,
    pub coin: Mutex<Decimal>,
    /// Баланс, который биржа покажет после каждого следующего ордера (пусто — минус исполненное).
    pub coin_after: Mutex<VecDeque<Decimal>>,
    pub withdrawals: Mutex<usize>,
    /// Решение 751: самый полный стакан (deep.rs); по умолчанию его нет и обычный виден весь.
    pub deep: super::deep::Deep,
}

#[derive(Clone)]
pub struct Shop(pub Arc<State>);

impl Shop {
    /// Обычный стакан: первые deep.top строк (0 — все).
    pub fn frozen(&self, asset: &Asset, side: Side) -> FrozenBook {
        let mut x = self.full(asset, side);
        x.book.bids.truncate(self.0.deep.top());
        x
    }

    pub fn full(&self, asset: &Asset, side: Side) -> FrozenBook {
        let id = VenueId(self.0.id.into());
        let now = Utc::now();
        FrozenBook {
            venue: id.clone(),
            asset: asset.clone(),
            side,
            book: OrderBook {
                venue: id,
                asset: asset.clone(),
                bids: self.0.bids.lock().unwrap().clone(),
                asks: vec![],
                exchange_time: None,
                received_at: now,
                cash: arb::core::types::Cash::Base,
            },
            // Ставка BingX 0,1 % из плана сделки; у DEX стенда комиссии нет.
            fee: BookFee {
                rate: match self.0.kind {
                    VenueKind::Cex => Decimal::new(1, 3),
                    VenueKind::Dex => Decimal::ZERO,
                },
                per_coin: false,
                asset: self.0.cur.lock().unwrap().to_string(),
                paid_in: None,
            },
            taken_at: now,
        }
    }

    pub fn order(&self, req: TradeRequest, market: bool) -> GatewayResult<TradeResult> {
        let s = &self.0;
        s.orders.lock().unwrap().push((req.clone(), market));
        let reply = s.replies.lock().unwrap().pop_front().unwrap_or(Reply::Fill);
        let err = |c, t: &str| Err(GatewayError::new(c, Some(req.venue.clone()), t));
        let out = match reply {
            Reply::Refuse(name) => Err(refusal(name, market)),
            Reply::Short => err(ErrorCode::InsufficientBalance, "составлено по формату: мало средств"),
            Reply::Lost => err(ErrorCode::OutcomeUnknown, "составлено по формату: ответа нет"),
            Reply::Fill | Reply::Empty | Reply::Upto(_) => {
                let max = match reply {
                    Reply::Empty => Decimal::ZERO,
                    Reply::Upto(x) => super::d(x).min(req.qty),
                    _ => req.qty,
                };
                let (mut got, mut sum) = (Decimal::ZERO, Decimal::ZERO);
                for l in s.bids.lock().unwrap().iter_mut() {
                    if got >= max || (!market && l.price < req.worst_price.get()) {
                        break;
                    }
                    let take = l.qty.min(max - got);
                    l.qty -= take;
                    got += take;
                    sum += take * l.price;
                }
                s.bids.lock().unwrap().retain(|l| l.qty > Decimal::ZERO);
                *s.coin.lock().unwrap() -= got;
                let status = match (got.is_zero(), got >= req.qty) {
                    (true, _) => TradeStatus::NotFilled,
                    (_, true) => TradeStatus::Filled,
                    _ => TradeStatus::PartiallyFilled,
                };
                Ok(TradeResult {
                    status,
                    filled_qty: got,
                    avg_price: if got.is_zero() { got } else { sum / got },
                    fees: vec![Fee {
                        asset: s.cur.lock().unwrap().to_string(),
                        amount: sum * Decimal::new(1, 3),
                        usd: None,
                        protocol: false,
                    }],
                    venue_ref: format!("deod-{}", s.orders.lock().unwrap().len()),
                    chain: None,
                    finished_at: Utc::now(),
                    executor: None,
                    request: req,
                })
            }
        };
        if let Some(c) = s.coin_after.lock().unwrap().pop_front() {
            *s.coin.lock().unwrap() = c;
        }
        if let Some(b) = s.after_order.lock().unwrap().pop_front() {
            *s.bids.lock().unwrap() = b;
        }
        out
    }
}
