//! Файл: venues/bsc_dex/quote/size_memory/mod.rs
//! Что делает: решение 642 — память котировок DEX подбора объёма. Подборы одной монеты между блоками повторяют те же
//! объёмы на тех же входах; запоминается только счёт маршрута (quote/v2_fallback.rs ordinary) — самая дорогая часть.
//! Всегда заново: свежесть головы и ленты, налоги, цена газа, отдельные формы с узлом (v2_fallback::candidates,
//! fluid_hop_pricing), разрешения, чаевые и газ нативной монеты (finish), внешние источники (venue.rs).
//!
//! Память действует только для подбора (quote_purpose Who::Size): финальная котировка, предпроверка, ордер, выход и экран
//! её не видят — предложение (OFFER) им не ставится. Монета с активным внешним источником (rfq_active.rs of_coin) — без памяти.
//! Запоминается, только если входы не сменились:
//! - отпечаток взят ДО копии пулов реестра (quote, раньше quote/mod.rs priced_at), сверен перед счётом и после него;
//! - он же равен отпечатку на момент первого допуска пулов в коробе подбора (gateway/calc_share.rs): короб
//!   (usable_reuse.rs, graph_reuse.rs) до конца подбора держит прежние факты пулов, и цена по ним не должна достаться
//!   следующему кандидату. Поведение самого подбора не меняется.
//!
//! Режимы dex.size_quote_memory: off или не задана — ничего; check — считается как сейчас, рядом сверяется с памятью; on —
//! ответ из памяти. Сводка раз в минуту — tally.rs.
//! Кто вызывает: venue.rs (quote), quote/market_selection.rs (enter, memo.rs), rfq_active.rs (mode), tests/size_quote_memory_642.rs.
//! От чего зависит: size_memory/{memo, bases, stamp, book, tally}.rs, gateway/{calc_share, quote_purpose, exit_scope}.rs, parts.rs.
//! Настройки: dex.size_quote_memory [площадка DEX].

mod bases;
pub mod book;
mod memo;
pub mod stamp;
mod tally;

use std::sync::Arc;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{Asset, Quote, Side};
use crate::gateway::errors::GatewayResult;
use crate::gateway::exit_scope;
use crate::gateway::quote_purpose::{self, Who};
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::parts::Parts;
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

tokio::task_local! {
    /// Отпечаток, взятый до котировки подбора, и сколько он стоил; есть — котировке можно пользоваться памятью.
    static OFFER: (Arc<Stamp>, Duration);
}

/// Что делает: котировка пулов (Quoting::quote); подбору объёма при включённой памяти — с отпечатком, взятым до неё.
/// Принимает: части адаптера, монету, сторону, количество. Возвращает и ошибки: как Quoting::quote.
pub(in crate::venues::bsc_dex) async fn quote(
    p: &Parts,
    asset: &Asset,
    side: Side,
    qty: Decimal,
) -> GatewayResult<Quote> {
    let q = p.quoting();
    let ours = mode(&p.ctx).is_some()
        && quote_purpose::who() == Who::Size
        && !exit_scope::is_exit()
        && !p.ctx.universe
        && !crate::venues::bsc_dex::rfq_active::of_coin(p, asset, Some(side));
    let t = Instant::now();
    let before = asset
        .contract
        .filter(|_| ours)
        .and_then(|c| Stamp::take(&q, c))
        .map(Arc::new);
    let took = t.elapsed();
    let work = Box::pin(q.quote(asset, side, qty));
    match before {
        Some(s) => offered(s, took, work).await,
        None => work.await,
    }
}

/// Выполняет котировку с предложением памяти: отпечаток взят до неё за время `took`. Ошибок своих нет.
pub async fn offered<F: Future>(before: Arc<Stamp>, took: Duration, work: F) -> F::Output {
    OFFER.scope((before, took), work).await
}
