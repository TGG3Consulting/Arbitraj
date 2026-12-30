//! Файл: venues/bsc_dex/tokens_convert.rs
//! Что делает: токены окружения, где выручка — не расчётная монета площадки: та же подписка и кэш decimals, что у рынка (общие Arc — без копий и
//! запросов к узлу), но usdt() отдаёт другую валюту, и целью маршрута становится она.
//! - anchored — решение 571 (проект 4.9а «Окружение convert_quoting»): валюта обмена выручки цикла dex_dex.proceeds_token;
//! - sold_for — решение 770: продажа монеты за валюту возврата R. Кроме адреса — её подпись (cash_label) и сами токены площадки (home): глубина пулов,
//!   граф и газ путей по-прежнему меряются в расчётной монете площадки, иначе общие книга глубин и граф считались бы заново на каждой котировке за R.
//!
//! Кто вызывает: venue_convert.rs, quote/bases_convert.rs (anchored); venue_sell_for.rs (sold_for); quote/*, exec/* (cash_label, home).
//! От чего зависит: tokens.rs (поля anchor, sold).
//! Настройки: venue.quote_asset [площадка DEX] — подпись, когда продаём за расчётную монету.

use std::sync::Arc;

use alloy_primitives::Address;

use crate::core::types::{Cash, Quote};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::tokens::Tokens;

/// Продажа за валюту R: подпись валюты запроса, её тикер и токены площадки без якоря.
pub struct Sold {
    cash: Cash,
    label: String,
    home: Tokens,
    /// Чего в выборе маршрута нет и почему — в Quote.pick.
    note: String,
}

impl Sold {
    /// То же на копии токенов момента снимка (tokens.rs pinned). Ошибок нет.
    pub(super) fn pinned(&self) -> Sold {
        Sold { cash: self.cash.clone(), label: self.label.clone(), home: self.home.pinned(), note: self.note.clone() }
    }
}

impl Tokens {
    /// Что делает: копия с якорем — usdt() = `currency`. Принимает: адрес валюты обмена. Ошибок нет.
    pub fn anchored(&self, currency: Address) -> Tokens {
        let mut t = self.clone();
        t.anchor = Some(currency);
        t
    }

    /// Копия для продажи за валюту `cash` (тикер, адрес). Принимает: её же, пояснение к выбору маршрута. Ошибок нет.
    pub(super) fn sold_for(&self, (ticker, currency): (&str, Address), note: String) -> Tokens {
        let mut t = self.anchored(currency);
        let cash = Cash::Token(Box::new((ticker.into(), currency)));
        t.sold = Some(Arc::new(Sold { cash, label: ticker.to_string(), home: self.clone(), note }));
        t
    }

    /// Подпись валюты, за которую идёт сделка: расчётная монета площадки или валюта продажи. Ошибки: NotConfigured — venue.quote_asset не задана.
    pub fn cash_label(&self, ctx: &Ctx) -> GatewayResult<String> {
        match &self.sold {
            Some(s) => Ok(s.label.clone()),
            None => ctx.text("venue.quote_asset"),
        }
    }

    /// Идёт ли сделка за другую валюту, не за расчётную монету площадки. Ошибок нет.
    pub fn other_cash(&self) -> bool {
        self.sold.is_some()
    }

    /// Токены площадки: usdt() — её расчётная монета и при продаже за другую валюту. В ней меряются глубина, граф и газ путей. Ошибок нет.
    pub fn home(&self) -> &Tokens {
        self.sold.as_ref().map_or(self, |s| &s.home)
    }

    /// Знаки расчётной монеты площадки; `own` — знаки валюты сделки. Ошибки: текст — при продаже за другую валюту они ещё не прочитаны.
    pub fn home_dec(&self, ctx: &Ctx, own: u8) -> Result<u8, String> {
        let Some(s) = &self.sold else { return Ok(own) };
        let d = s.home.usdt(ctx).map_err(|e| e.message)?;
        s.home.decimals_known(d).ok_or_else(|| format!("decimals расчётной монеты {d} ещё не прочитаны"))
    }

    /// Котировка с валютой, в которой названа её цена. Продажа за расчётную монету — как есть. Ошибок нет.
    pub(super) fn marked(&self, mut q: Quote) -> Quote {
        if let Some(s) = &self.sold {
            q.cash = s.cash.clone();
            q.pick = Some(s.note.clone());
        }
        q
    }
}
