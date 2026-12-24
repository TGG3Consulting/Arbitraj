//! Файл: venues/bsc_dex/quote/size_memory/mod.rs
//! Что делает: решение 642 — память котировок DEX подбора объёма. Подборы одной монеты между блоками повторяют те же
//! объёмы на тех же входах; запоминается только счёт маршрута (quote/v2_fallback.rs ordinary) — самая дорогая часть.
//! Всегда заново: свежесть головы и ленты, налоги, цена газа, отдельные формы с узлом (v2_fallback::candidates,
//! fluid_hop_pricing), разрешения, чаевые и газ нативной монеты (finish), внешние источники (venue.rs).
//!
//! Вход отдельный: контракт quote_for_size (venue.rs) зовёт только подбор кандидата (core/size_source.rs). Финальная
//! котировка, предпроверка, продажа, докупка, перегон и экран идут через quote и сюда не заходят (сторож —
//! tests/size_memory_path_642.rs). Монета с активным внешним источником (rfq_active.rs of_coin) — без памяти: обычный quote.
//! У монеты без источников котировка площадки — ровно котировка пулов, её и считает этот вход.
//! Запоминается, только если входы не сменились:
//! - отпечаток взят ДО копии пулов реестра (begin, раньше quote/mod.rs priced_at), сверен перед счётом и после него;
//! - он же равен отпечатку на момент первого допуска пулов в коробе подбора (gateway/calc_share.rs): короб
//!   (usable_reuse.rs, graph_reuse.rs) до конца подбора держит прежние факты пулов, и цена по ним не должна достаться
//!   следующему кандидату. Поведение самого подбора не меняется.
//!
//! Режимы dex.size_quote_memory: off или не задана — обычный quote; check — считается, рядом сверяется с памятью; on —
//! ответ из памяти. Сводка раз в минуту — tally.rs.
//! Кто вызывает: venue.rs (quote_for_size), quote/market_selection.rs (Memory — параметр типа, count.rs), rfq_active.rs
//! (mode), тесты.
//! От чего зависит: size_memory/{memo, bases, stamp, book, tally}.rs, quote/count.rs, gateway/{calc_share, quote_purpose}.rs.
//! Настройки: dex.size_quote_memory [площадка DEX].

mod bases;
pub mod book;
mod memo;
pub mod stamp;
mod tally;

use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use rust_decimal::Decimal;

use super::count::Count;
use super::{Quoting, cpu, routing::Input, vista_pricing};
use crate::core::types::{Asset, Quote, Side};
use crate::gateway::contract::Venue;
use crate::gateway::errors::GatewayResult;
use crate::gateway::quote_purpose::{self, Who};
use crate::gateway::urgency::{self, Urgency};
use crate::venues::bsc_dex::BscDex;
use crate::venues::bsc_dex::ctx::Ctx;
use bases::Bases;
pub use memo::{Memo, enter};
use stamp::Stamp;

/// Настройка режима.
pub const SETTING: &str = "dex.size_quote_memory";

/// Режим памяти (выключено — None).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Check,
    On,
}

/// Режим площадки. Не задана или off — None. Ошибок нет.
pub fn mode(ctx: &Ctx) -> Option<Mode> {
    match ctx.settings.text(SETTING, ctx.at()).ok()?.as_str() {
        "check" => Some(Mode::Check),
        "on" => Some(Mode::On),
        _ => None,
    }
}

/// Память одной котировки подбора: отпечаток, взятый до неё, и сколько он стоил.
pub struct Memory {
    mode: Mode,
    before: Arc<Stamp>,
    took: Duration,
}

/// Что делает: до котировки — взять отпечаток и, если подбор только начался, сделать его опорой короба. Принимает:
/// котировку площадки, монету. Возвращает: None — память выключена или входы не отследить. Ошибок нет.
pub fn begin(q: &Quoting, coin: Address) -> Option<Memory> {
    let mode = mode(&q.ctx)?;
    let t = Instant::now();
    let before = Stamp::take(q, coin).map(Arc::new);
    if let Some(b) = Bases::current() {
        b.open(bases::owner(q, coin), before.clone());
    }
    Some(Memory {
        mode,
        before: before?,
        took: t.elapsed(),
    })
}

/// Что делает: котировка точки подбора объёма (контракт quote_for_size). Принимает: адаптер, монету, сторону, количество.
/// Возвращает и ошибки: как quote площадки.
pub(in crate::venues::bsc_dex) async fn quote(
    v: &BscDex,
    asset: &Asset,
    side: Side,
    qty: Decimal,
) -> GatewayResult<Quote> {
    let p = &v.p;
    if mode(&p.ctx).is_none() {
        return v.quote(asset, side, qty).await;
    }
    let q = p.quoting();
    let ours =
        quote_purpose::who() == Who::Size && !p.ctx.universe && !vista_pricing::cash_market(p);
    let memory = asset.contract.filter(|_| ours).and_then(|c| begin(&q, c));
    let Some(memory) =
        memory.filter(|_| !crate::venues::bsc_dex::rfq_active::of_coin(p, asset, Some(side)))
    else {
        return v.quote(asset, side, qty).await;
    };
    let class = urgency::is_set().unwrap_or(Urgency::Quote);
    urgency::scope(class, Box::pin(pools(&q, asset, side, qty, memory))).await
}

/// Котировка пулов с памятью: те же проверки и порядок, что у Quoting::quote. Ошибки: как у него.
async fn pools(
    q: &Quoting,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    m: Memory,
) -> GatewayResult<Quote> {
    q.swap_mode()?;
    q.heads.fresh(&q.ctx)?;
    q.lag.check(&q.ctx)?;
    q.priced_by(asset, side, qty, m).await
}

impl Count for Memory {
    type Seen = Option<Box<Memo>>;

    fn enter(
        self,
        q: &Quoting,
        pick: &Quoting,
        i: &Input,
        single: bool,
        native: bool,
    ) -> Self::Seen {
        memo::enter(self, q, pick, i, single, native)
    }

    async fn run<F>(seen: Self::Seen, q: &Quoting, work: Pin<Box<F>>) -> GatewayResult<Quote>
    where
        F: Future<Output = GatewayResult<Quote>> + Send + 'static,
    {
        let known = seen.as_ref().and_then(|m| m.answer());
        let raw = match known {
            Some(q) => Ok(q),
            None => cpu::run(&q.ctx, work).await,
        };
        if let Some(m) = seen {
            m.settle(q, &raw);
        }
        raw
    }
}
