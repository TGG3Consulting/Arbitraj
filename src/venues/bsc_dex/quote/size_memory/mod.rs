//! Файл: venues/bsc_dex/quote/size_memory/mod.rs
//! Что делает: решение 642 — память котировок DEX подбора объёма. Подборы одной монеты между блоками повторяют те же
//! объёмы на тех же входах; запоминается только счёт маршрута (quote/v2_fallback.rs ordinary) — самая дорогая часть.
//! Всегда заново: свежесть головы и ленты, налоги, цена газа, отдельные формы с узлом (v2_fallback::candidates,
//! fluid_hop_pricing), разрешения, чаевые и газ нативной монеты (finish), внешние источники (venue.rs).
//!
//! Входы отдельные: контракт quote_for_size и quote_fills_for_size (venue.rs) зовёт только подбор кандидата
//! (core/size_point.rs). Финальная котировка, предпроверка, продажа, докупка, перегон и экран идут через quote и quote_fills
//! и сюда не заходят (сторож — tests/size_memory_path_642.rs). Монета с активным внешним источником (rfq_active.rs of_coin) —
//! без памяти: обычный метод. У монеты без источников котировка площадки — ровно котировка пулов, её и считает этот вход.
//! Запоминается, только если входы не сменились:
//! - отпечаток взят ДО копии пулов реестра (begin, раньше quote/mod.rs priced_at), сверен перед счётом и после него;
//! - он же равен отпечатку на момент первого допуска пулов в коробе подбора (gateway/calc_share.rs): короб
//!   (usable_reuse.rs, graph_reuse.rs) до конца подбора держит прежние факты пулов, и цена по ним не должна достаться
//!   следующему кандидату. Поведение самого подбора не меняется. Опору ставит entry.rs give — общее начало доли глубины и
//!   котировки, какая бы из них ни шла первой.
//!
//! Режимы dex.size_quote_memory: off или не задана — обычный quote; check — считается, рядом сверяется с памятью; on —
//! ответ из памяти. Сводка раз в минуту — tally.rs.
//! Кто вызывает: venue.rs (quote_for_size, quote_fills_for_size), quote/market_selection.rs (Memory — параметр типа,
//! count.rs), rfq_active.rs (mode), тесты.
//! От чего зависит: size_memory/{entry, memo, bases, stamp, book, tally}.rs, quote/count.rs, gateway/calc_share.rs.
//! Настройки: dex.size_quote_memory [площадка DEX].

mod bases;
pub mod book;
mod entry;
mod memo;
pub mod stamp;
mod tally;

use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy_primitives::Address;

use super::count::Count;
use super::{Quoting, cpu, routing::Input};
use crate::core::types::Quote;
use crate::gateway::errors::GatewayResult;
use crate::venues::bsc_dex::ctx::Ctx;
use bases::Bases;
pub(in crate::venues::bsc_dex) use entry::{fills, quote};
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
