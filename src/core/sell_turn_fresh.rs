//! Файл: core/sell_turn_fresh.rs
//! Что делает: решение 415 (t200) — котировка продажи сделки под ходом очереди продажи счёта (sell_turn.rs): данные
//! котировки не раньше прошлой исполненной продажи на этом ключе (след Last; признаки свежести — sell_turn_last.rs).
//!
//! Не свежо — ждём тика монеты (stuck_lag.rs Ticks: событие пула / стакана монеты) и котируем снова, не дольше
//! feed.stale_after_ms площадки (данные, не отражающие нашу же продажу дольше этого, — устаревшие). Срок вышел (или
//! настройка не задана) — продажа идёт по последней котировке, как до решения 415 (площадка всё равно сверяет цену с
//! худшей ценой запроса перед отправкой ордера), строка Warn журнала core.sell_turn.
//! Ошибка котировки возвращается сразу (след остаётся для следующей котировки).
//! Решение 770: у сделки со снимком валют на бирже след — конец прошлой продажи её пары (sale_marks.rs ended), а не ключа очереди: стаканы пар разные,
//! и свежий стакан одной о другой не говорит. Срок, тики и одна строка Warn — те же.
//! Кто вызывает: core/sell.rs, core/sell_range_run.rs (quote — под ходом до ордера); core/stuck.rs, core/relay.rs,
//! core/relay_here.rs (once — котировка-решение: ход только на время котировки).
//! Ревью 2 t200 (М-1): котировка-решение (once, Use::Decision) свежести не ждёт — одна котировка под ходом, без
//! ожидания и строки Warn, след не трогает; ждёт свежести и снимает след только котировка продажи (Use::Sale).
//! От чего зависит: sell_turn.rs, sell_turn_last.rs (pools_fresh, after), trade_ops.rs (deal_quote), stuck_lag.rs
//! (Ticks), exec_book.rs (Book), deps.rs (журнал), settings.
//! Настройки: feed.stale_after_ms [площадка] — предел ожидания данных после прошлой продажи (существующая настройка).

use std::future::Future;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::core::types::{Cash, Quote, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;
use super::sell_turn::{Last, Turn};
use super::sell_turn_last::{after, pools_fresh};
use super::stuck_lag::Ticks;

/// Для чего котировка: продажа (котировка ведёт к ордеру под тем же ходом) или решение (ход — только на котировку).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Котировка продажи: срок вышел — продажа по последней котировке, след снят.
    Sale,
    /// Котировка-решение (ревью 2, М-1): одна котировка под ходом — без ожидания свежести и Warn, след не трогает.
    Decision,
}

/// Итог котировки продажи сделки: (выручка чистыми, котировка, стакан котировки биржи) — как trade_ops::deal_quote.
pub type Quoted = Result<(Decimal, Quote, Option<super::exec_book::Book>), OpError>;

/// Что делает: котировка продажи сделки (trade_ops::deal_quote) под ходом — не раньше прошлой продажи ключа (шапка).
/// Принимает: ядро, сделку, ход. Возвращает и ошибки: как deal_quote.
pub async fn quote(core: &Core, deal: &Deal, turn: &mut Turn) -> Quoted {
    Box::pin(quote_as(core, deal, turn, Use::Sale)).await
}

/// Apply the return fee to automatic guards only. Manual, unconditional sale can
/// still execute when the withdrawal directory is temporarily unavailable.
pub(super) async fn settled(core: &Core, deal: &Deal, quote: Quoted) -> Quoted {
    let (net, q, book) = quote?;
    if !super::manual_price::needs_individual_return(core, deal) {
        return Ok((net, q, book));
    }
    let net = super::manual_price::own_return(core, deal, &q, super::relay_part::qty(deal), net).await?;
    Ok((net, q, book))
}

pub(super) async fn guarded(core: &Core, deal: &Deal, turn: &mut Turn) -> Quoted {
    let raw = Box::pin(quote(core, deal, turn)).await;
    Box::pin(settled(core, deal, raw)).await
}

/// Что делает: как quote, для продажи или решения (Use). Принимает: ядро, сделку, ход, назначение. Возвращает и
/// ошибки: как deal_quote.
pub async fn quote_as(core: &Core, deal: &Deal, turn: &mut Turn, u: Use) -> Quoted {
    let f = || Box::pin(super::trade_ops::deal_quote(core, deal));
    Box::pin(quote_with(core, deal, turn, u, f)).await
}

/// Что делает: котировка-решение (режим застрявшей монеты, перегон, продажа здесь): ход берётся только на время
/// котировки и сразу снимается — котировка не попадает между котировкой и ордером другой продажи ключа. Принимает:
/// ядро, сделку. Возвращает и ошибки: как deal_quote.
pub async fn once(core: &Core, deal: &Deal) -> Quoted {
    let mut t = super::sell_turn::take(&deal.at, deal.held_asset()).await;
    let q = Box::pin(quote_as(core, deal, &mut t, Use::Decision)).await;
    drop(t);
    q
}

/// То же; `locked` — стоит ли замок обменов: под ним другие пары биржи не смотрят (решение 770). Возвращает и ошибки: как once.
pub(super) async fn once_as(core: &Core, deal: &Deal, locked: bool) -> Quoted {
    let mut t = super::sell_turn::take(&deal.at, deal.held_asset()).await;
    let f = || Box::pin(super::trade_ops::deal_quote_as(core, deal, locked));
    let q = Box::pin(quote_with(core, deal, &mut t, Use::Decision, f)).await;
    drop(t);
    q
}

/// Что делает: как once, в форме trade_ops::deal_value (выручка и котировка, ошибка — текстом). Принимает: ядро,
/// сделку. Ошибки: текст причины.
pub async fn value(core: &Core, deal: &Deal) -> Result<(Decimal, Quote), String> {
    let raw = Box::pin(once(core, deal)).await;
    Box::pin(settled(core, deal, raw))
        .await
        .map(|(v, q, _)| (v, q))
        .map_err(|e| e.message)
}

/// Что делает: котировка `f` под ходом с проверкой свежести и ожиданием (шапка). Открыта для тестов (котировка — от
/// вызывающего). Принимает: ядро, сделку (площадка, монета тика), ход, назначение (Use), котировку. Возвращает:
/// котировку — свежую, или последнюю по сроку; ошибку котировки — сразу. Ошибок своих нет.
pub async fn quote_with<F, Fut>(
    core: &Core,
    deal: &Deal,
    turn: &mut Turn,
    u: Use,
    mut f: F,
) -> Quoted
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Quoted>,
{
    // Ревью 2 t200 (М-1): решению свежесть не нужна — его продажа проверит её сама.
    if u != Use::Sale {
        return f().await;
    }
    let pair = own_pair(core, deal);
    let last = match &pair {
        Some(cash) => super::sale_marks::ended(core, &deal.at, deal.held_asset(), cash).map(of_pair),
        None => turn.last().cloned(),
    };
    let Some(last) = last else {
        return f().await;
    };
    let mut seen = || match &pair {
        Some(cash) => super::sale_marks::shown(core, &deal.at, deal.held_asset(), cash, last.at),
        None => turn.seen(),
    };
    let v = &deal.at;
    let wait = stale_ms(core, v);
    let until = Instant::now() + Duration::from_millis(wait.unwrap_or(0));
    // Подписка — до первой котировки: тик, пришедший во время котировки, не теряется (как в stuck.rs).
    let mut ticks = Ticks::new(core);
    loop {
        let early = pools_fresh(core, v, &last);
        let q = f().await;
        let fresh = match &q {
            // Решение 770: продаём в другой паре, чем та, чьего кадра ждём: её кадр уже сверен с её продажей (sell_pair.rs frame). Своего никто не видел — время её продажи остаётся.
            Ok((_, x, _)) if pair.as_ref().is_some_and(|own| !super::sell_for::one_pair(deal, &super::sell_for::pair(deal, x), own)) => return q,
            Ok((_, x, _)) => after(core, v, &last, early, x),
            Err(_) => return q,
        };
        if fresh {
            seen();
            return q;
        }
        if Instant::now() >= until || !ticks.next(core, deal, Some(until)).await {
            seen();
            Box::pin(warn(core, deal, &last, pair.as_ref(), wait)).await;
            return q;
        }
    }
}

/// Пара, чьего стакана ждёт продажа (решение 770). None — снимка валют у сделки нет, списка валют нет ни у одной биржи (время пар тогда не пишется) или
/// это DEX: след очереди, как раньше. Ошибок нет.
fn own_pair(core: &Core, deal: &Deal) -> Option<Cash> {
    deal.cash.as_ref().filter(|_| core.inner.cash_rates.any())?;
    (super::trade_ops::kind(core, &deal.at) == Ok(VenueKind::Cex)).then(|| super::deal_cash::planned(deal))
}

/// След продажи пары: у биржи нужно только её время. Ошибок нет.
fn of_pair(at: DateTime<Utc>) -> Last {
    Last { deal: String::new(), at, block: None, pools: vec![], known: false }
}

/// feed.stale_after_ms площадки (None — не задана). Ошибок нет.
pub(super) fn stale_ms(core: &Core, v: &VenueId) -> Option<u64> {
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    core.inner
        .deps
        .settings
        .integer("feed.stale_after_ms", at)
        .ok()
}

/// Строка Warn журнала core.sell_turn: данные после прошлой продажи не пришли за срок. Принимает: ядро, сделку, след,
/// пару, если след — её (решение 770), срок (None — настройка не задана). Ошибок нет.
async fn warn(core: &Core, deal: &Deal, last: &Last, pair: Option<&Cash>, wait: Option<u64>) {
    let why = match wait {
        Some(ms) => format!("за feed.stale_after_ms = {ms} мс данных после неё не пришло"),
        None => "feed.stale_after_ms площадки не задана — ждать нечем".to_string(),
    };
    let coin = &deal.direction.asset.ticker;
    let (what, whose) = match pair {
        Some(cash) => {
            let cur = super::deal_cash::name(deal, &deal.at, cash).unwrap_or_else(|| "основной валюте".to_string());
            (format!("{coin} к {cur}"), "прошлой продажи этой пары".to_string())
        }
        None => (coin.clone(), format!("продажи сделки {}", last.deal)),
    };
    let text = format!(
        "{}: котировка продажи {what} на {} не доказуемо новее {whose} ({}{}) — {why}; продажа идёт по \
         последней котировке, как до решения 415",
        deal.id,
        deal.at.0,
        last.at,
        last.block
            .map(|b| format!(", блок {b}"))
            .unwrap_or_default()
    );
    core.inner
        .deps
        .log(Level::Warn, "core.sell_turn", Some(&deal.at.0), text, None)
        .await;
}
