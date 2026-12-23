//! Книга подписанных котировок одного источника (Swaap или Renegade) по кошельку — как dexalot/routing_book.rs.
//! Ключ — (кошелёк, keccak calldata) = RouteMode::Rfq(id); take однократен: две сделки на одну котировку невозможны.
//! Кто вызывает: rfq_api/firm.rs (put), rfq_api/routing.rs (candidates, breaks), hashflow/execute.rs (take).
//! От чего зависит: rfq_api/proof.rs. Настройки: *.trading, *.min_validity_ms (через enabled / timely).
use super::{Kind, Saved, enabled, timely};
use crate::{
    core::types::{Asset, Side},
    venues::bsc_dex::{num, parts::Parts, quote::white_state, wallet},
};
use alloy_primitives::{Address, B256, Bytes, U256};
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(in crate::venues::bsc_dex) struct Ticket {
    pub(super) proof: Saved,
    pub(super) data: Bytes,
    pub(super) spent: U256,
    pub(super) received: U256,
    pub(super) gas: u64,
    pub(super) requested_output: Option<U256>,
    pub(super) head: white_state::Head,
    pub(super) generation: u64,
    pub(super) di: u8,
    pub(super) dout: u8,
}
impl Ticket {
    /// Что делает: (монета, деньги, decimals монеты, decimals денег) по стороне сделки.
    pub(super) fn sides(&self, buy: bool) -> (U256, U256, u8, u8) {
        if buy {
            (self.requested_output.unwrap_or(self.received), self.spent, self.dout, self.di)
        } else {
            (self.spent, self.received, self.di, self.dout)
        }
    }
}

/// Билеты по (кошельку, keccak calldata).
type Rows = HashMap<(Address, B256), Arc<Ticket>>;
#[derive(Clone, Default)]
pub(in crate::venues::bsc_dex) struct Book {
    tickets: Arc<Mutex<Rows>>,
}
impl Book {
    /// Что делает: кладёт котировку, попутно убирает истёкшие.
    pub(super) fn put(&self, t: Arc<Ticket>) {
        let mut rows = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let now = chrono::Utc::now().timestamp().max(0) as u64;
        rows.retain(|_, v| v.proof.expiry > now);
        rows.insert((t.proof.call.payer, t.proof.call.calldata), t);
    }
    /// Что делает: забирает котировку под исполнение (единственная копия). Возвращает: None — нет или уже взята.
    pub(in crate::venues::bsc_dex) fn take(&self, who: Address, id: B256) -> Option<Arc<Ticket>> {
        self.tickets.lock().ok()?.remove(&(who, id))
    }
    /// Что делает: пара (вход, выход) сделки: покупка — валюта сети → монета, продажа — наоборот.
    pub(super) fn pair(p: &Parts, a: &Asset, s: Side) -> Option<(Address, Address)> {
        let coin = a.contract?;
        let cash = p.tokens.usdt(&p.ctx).ok()?;
        Some(if s == Side::Buy { (cash, coin) } else { (coin, cash) })
    }
    /// Что делает: живые котировки этого кошелька на пару и сторону (то же поколение настроек, срок с запасом).
    pub(super) fn candidates(&self, p: &Parts, k: Kind, a: &Asset, s: Side) -> Vec<Arc<Ticket>> {
        let (Some(pair), Ok(who)) = (Self::pair(p, a, s), wallet::signer::address(&p.ctx)) else {
            return vec![];
        };
        let ctx = &p.ctx;
        let Ok(rows) = self.tickets.lock() else { return vec![] };
        rows.values()
            .filter(|v| {
                (v.proof.input, v.proof.output) == pair
                    && v.proof.call.payer == who
                    && v.generation == ctx.settings.generation()
                    && timely(ctx, k, v.proof.expiry)
            })
            .cloned()
            .collect()
    }
    /// Что делает: объёмы монеты живых котировок не больше max — изломы для подбора размера (venue.rs quote_breaks).
    pub(in crate::venues::bsc_dex) fn breaks(&self, p: &Parts, k: Kind, a: &Asset, s: Side, max: Decimal) -> Vec<Decimal> {
        if !enabled(&p.ctx, k) {
            return vec![];
        }
        self.candidates(p, k, a, s)
            .iter()
            .filter_map(|v| {
                let (coin, _, cd, _) = v.sides(s == Side::Buy);
                num::to_decimal(coin, cd).filter(|v| *v > Decimal::ZERO && *v <= max)
            })
            .collect()
    }
}
