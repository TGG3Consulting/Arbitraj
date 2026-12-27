//! Файл: venues/bsc_dex/closed/watch.rs
//! Что делает: решение 627 — каждый невход закрытой транзакции проверяется фоном, пока его целевой блок не окончателен
//! (finalized): при перестройке цепи блок с тем же номером строят заново, и старый бандл мог войти, когда сделка уже закрыта
//! «без монет».
//! Решение 670: проверка одна на кошелёк, сколько бы невходов у него ни было (closed/watch_wallet.rs) — на голову один запрос nonce, а
//! квитанция читается, только когда nonce невхода занят, и ещё раз, когда его блок стал окончателен.
//! Вошла продажа: выручка на кошельке. Её данные остаются в gateway/closed_past.rs, и открытая сделка засчитает её при следующем шаге —
//! сверке остатка (core/closed_late.rs) или попытке продать (closed/sale.rs earlier); событие — человеку.
//! Вошла покупка: монеты куплены и ничьи — событие владельцу send.private_late_buy, новые покупки этой монеты этим
//! кошельком стоят до его ответа (closed/stop.rs), запомненный nonce поднят. Сделку бот сам не открывает. Вошла с откатом —
//! closed/guard.rs. Разрешение (730) вошло позже — ничего, откатилось — запись журнала. Невходы переживают перезапуск (wallet/closed_row.rs), проверка продолжается.
//! Кто вызывает: closed/late.rs, wallet/queue_watch.rs (после запуска). От чего зависит: closed/{watch_wallet, guard, stop}.rs,
//! node/{call, heads}.rs, exec/fill.rs, wallet/{closed_row, queue_ref, signer}.rs, gateway/closed_past.rs. Настройки: нет.

use alloy_primitives::{Address, U64};
use rust_decimal::Decimal;

use crate::core::coin_key::parse_rid;
use crate::gateway::closed_past::{self, Past};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::fill;
use super::super::node::{abi::IERC20, call, heads::Heads};
use super::super::num;
use super::super::parts::Parts;
use super::super::send::receipt::Receipt;
use super::super::send::stats::Stats;
use super::super::wallet::closed_row::{self, Miss};
use super::super::wallet::{queue_ref::QueueRef, signer};
use super::path::Purpose;
use super::watch_wallet::{self, Wallet};
use super::{builders, guard, stop};

/// Берёт невход под проверку (уже взят — ничего). Ошибок нет.
pub fn spawn(ctx: Ctx, heads: Heads, stats: Stats, queue: QueueRef, key: String, miss: Miss) {
    if let Some((req, pend)) = miss.sale() {
        closed_past::remember(&miss.deal, Past { hash: miss.hash, nonce: miss.nonce, req, pend });
    }
    watch_wallet::add(Wallet { ctx, heads, stats, queue, key }, miss);
}

/// После запуска: невходы кошелька из SQLite — снова под проверку. Другие сети — ничего. Ошибок нет.
pub async fn resume(p: &Parts) {
    if !builders::here(&p.ctx) {
        return;
    }
    let (Some(row), Ok(w)) = (closed_row::load(&p.ctx).await, p.ctx.wallet()) else {
        return;
    };
    for m in row.missed {
        spawn(p.ctx.clone(), p.heads.clone(), p.stats.clone(), p.nonces.queue_ref(), w.queue_key.clone(), m);
    }
}

/// Сколько монет пришло на кошелёк по квитанции. None — не монета с адресом, событий нет или узел не ответил. Ошибок нет.
pub async fn got(ctx: &Ctx, miss: &Miss, r: &Receipt) -> Option<Decimal> {
    let token: Address = parse_rid(&miss.coin).0.parse().ok()?;
    let units = fill::moved(r, token, None, Some(signer::address(ctx).ok()?));
    let dec = call::view(ctx, token, &IERC20::decimalsCall {}, "latest").await.ok()?;
    num::to_decimal(units, dec).filter(|n| !n.is_zero()).map(|n| n.normalize())
}

/// Транзакция закрытой сделки оказалась в блоке. Ошибок нет.
pub(super) async fn landed(ctx: &Ctx, stats: &Stats, queue: &QueueRef, miss: &Miss, r: Receipt) {
    let block = r.block_number.to::<u64>();
    // Отставший узел отдал бы занятый nonce ещё раз.
    queue.consumed(miss.nonce + 1);
    // Разрешение, выясненное после перезапуска: сделка не названа, монет оно не меняет.
    if miss.approval() {
        if r.status != U64::from(1u8) {
            guard::approval(ctx.clone(), miss.hash, block).await;
        }
        return;
    }
    if r.status != U64::from(1u8) {
        let purpose = match (miss.sell, miss.coin.is_empty()) {
            (true, _) => Purpose::Sell,
            (_, true) => Purpose::Cycle,
            _ => Purpose::Buy,
        };
        return guard::reverted(ctx.clone(), stats.clone(), miss.hash, block, purpose).await;
    }
    let held = stop::put(ctx, miss).await;
    let what = match (miss.sell, miss.coin.is_empty()) {
        (true, _) => format!("продажа {}", miss.ticker),
        (_, true) => "транзакция круга".to_string(),
        _ => format!("покупка {}", miss.ticker),
    };
    let coins = match got(ctx, miss, &r).await {
        _ if miss.sell => " Монеты проданы. Сделка ещё открыта — бот засчитает ей выручку при следующем шаге; закрыта — выручка в её итог не вошла.".to_string(),
        _ if miss.coin.is_empty() => " Газ и прибыль круга в учёт не попали.".to_string(),
        Some(n) => format!(" Куплено {n} {} ({}).", miss.ticker, miss.coin),
        None => format!(" Сколько куплено {} ({}) — не прочитано, смотрите транзакцию.", miss.ticker, miss.coin),
    };
    let text = format!(
        "Закрытая {what} сделки {} вошла в блок {block} после того, как была признана невошедшей (перестройка цепи): \
         tx {:#x}.{coins} Полученное — на кошельке {}{}.{held}",
        if miss.deal.is_empty() { "—" } else { &miss.deal },
        miss.hash,
        ctx.account.as_deref().unwrap_or("—"),
        if miss.sell { "" } else { ", ни за какой сделкой не числится" },
    );
    ctx.log(Level::Error, "send.private_late_buy", text.clone(), None).await;
    stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.private_late_buy".into(), text });
}
