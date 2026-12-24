//! Файл: venues/bsc_dex/closed/stop.rs
//! Что делает: решение 627 — когда закрытая покупка этой монеты этим кошельком не начинается. (1) Прошлая покупка вошла
//! после закрытия сделки (closed/watch.rs): деньги потрачены, в учёте их нет — стоп до ответа человека. Стоп — настройка
//! монеты coin.late_buy с текстом «кошелёк <id>: …»: видна на экране «Монеты», переживает перезапуск; человек разобрался —
//! снимает стоп там же. Действует на все покупки площадки (venue.rs trade_logs), пауза (2) — только на закрытые. (2) send.private_miss_max невходов подряд — пауза покупок монеты на send.private_miss_pause_s; вошла — счёт с нуля. Ядро
//! невходы ошибками подряд не считает (core/risk_count.rs), поэтому предел свой. Считаются только блоки своих строителей:
//! чужой блок ничего не говорит о нашей покупке. Не заданы обе — предела нет.
//! Продаж ни то, ни другое не касается.
//! Кто вызывает: venue.rs (late), closed/{path, send, watch}.rs. От чего зависит: settings/store.rs, closed/guard.rs (builder_of), send/stats.rs.
//! Настройки: coin.late_buy [монета] (пишет), send.private_miss_max, send.private_miss_pause_s [площадка].

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::coin_key::scope_id;
use crate::core::types::{Asset, Side, TradeRequest};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::send::stats::Stats;
use super::super::wallet::closed_row::Miss;
use super::guard;

const LATE: &str = "coin.late_buy";
/// Что сделать человеку и где.
const HOW: &str = "Продайте или переведите эти монеты сами, затем снимите стоп: экран «Монеты» → «Вошло после закрытия сделки» → \
                   «Снять стоп» (настройка coin.late_buy)";
/// Кто пишет настройку (журнал настроек).
const BY: &str = "защита решения 627: покупка вошла после закрытия сделки";

/// Невходов подряд и до какого момента пауза.
type Count = (u64, Option<Instant>);

/// (площадка, кошелёк, монета) → невходы подряд. Память процесса: после перезапуска — с нуля.
static MISSES: LazyLock<Mutex<HashMap<String, Count>>> = LazyLock::new(Default::default);

fn key(ctx: &Ctx, coin: &str) -> String {
    format!("{}|{}|{coin}", ctx.place.id, ctx.account.as_deref().unwrap_or_default())
}

/// Метка кошелька в тексте стопа.
fn mark(ctx: &Ctx) -> String {
    format!("кошелёк {}: ", ctx.account.as_deref().unwrap_or("—"))
}

/// Не стоит ли покупка монеты после поздно вошедшей — любым исполнителем, в том числе по подписанным котировкам: монеты уже
/// куплены. Только Ethereum. Ошибки: NotApplicable с причиной — ничего не отправлено, ошибкой площадки не считается.
pub fn late(ctx: &Ctx, req: &TradeRequest) -> GatewayResult<()> {
    if req.side != Side::Buy || !super::builders::here(ctx) {
        return Ok(());
    }
    let (asset, coin) = (&req.asset, scope_id(&req.asset));
    let late = ctx.settings.get_exact(LATE, &Scope::Coin(coin.clone()));
    if let Some(text) = late.as_ref().and_then(|v| v.as_str()).filter(|t| t.contains(&mark(ctx))) {
        let why = format!("Покупки {} этим кошельком стоят до ответа человека: {text}. {HOW}", asset.ticker);
        return Err(ctx.err(ErrorCode::NotApplicable, why));
    }
    Ok(())
}

/// Не на паузе ли закрытые покупки монеты после невходов. Ошибки: как late.
pub fn paused(ctx: &Ctx, asset: &Asset) -> GatewayResult<()> {
    let until = MISSES.lock().unwrap_or_else(|p| p.into_inner()).get(&key(ctx, &scope_id(asset))).and_then(|c| c.1);
    if let Some(left) = until.and_then(|t| t.checked_duration_since(Instant::now())) {
        let why = format!("Покупки {} на паузе ещё {} с: закрытые покупки не вошли send.private_miss_max раз подряд", asset.ticker, left.as_secs() + 1);
        return Err(ctx.err(ErrorCode::NotApplicable, why));
    }
    Ok(())
}

/// Ставит стоп покупок монеты этим кошельком. Возвращает: что сказать человеку (пусто — не покупка монеты). Ошибок нет.
pub async fn put(ctx: &Ctx, miss: &Miss) -> String {
    if miss.coin.is_empty() {
        return String::new();
    }
    let scope = Scope::Coin(miss.coin.clone());
    let mut text = format!("{}сделка {}, tx {:#x}", mark(ctx), miss.deal, miss.hash);
    // Стоп другого кошелька по этой же монете остаётся.
    if let Some(old) = ctx.settings.get_exact(LATE, &scope).as_ref().and_then(|v| v.as_str()) {
        text = format!("{old}; {text}");
    }
    match ctx.settings.set(LATE, scope, Some(json!(text)), BY).await {
        Ok(_) => format!(" Новые покупки {} этим кошельком стоят. {HOW}", miss.ticker),
        Err(e) => format!(" Стоп покупок монеты НЕ записан ({e:?}) — остановите её вручную"),
    }
}

/// Закрытая покупка вошла — счёт с нуля. Ошибок нет.
pub fn bought(ctx: &Ctx, coin: &str) {
    MISSES.lock().unwrap_or_else(|p| p.into_inner()).remove(&key(ctx, coin));
}

/// Закрытая покупка не вошла: счёт подряд и пауза (см. шапку); круг — ничего. Ошибок нет.
pub async fn missed(ctx: Ctx, stats: Stats, miss: Miss) {
    if miss.coin.is_empty() {
        return;
    }
    let (Ok(max), Ok(pause)) = (ctx.int("send.private_miss_max"), ctx.int("send.private_miss_pause_s")) else {
        return;
    };
    if !matches!(guard::builder_of(&ctx, miss.last).await, Ok(Some(_))) {
        return;
    }
    let n = {
        let mut m = MISSES.lock().unwrap_or_else(|p| p.into_inner());
        let c = m.entry(key(&ctx, &miss.coin)).or_default();
        c.0 += 1;
        let n = c.0;
        if n >= max {
            *c = (0, Some(Instant::now() + Duration::from_secs(pause)));
        }
        n
    };
    if n < max {
        return;
    }
    let text = format!("Покупки {}: {n} невхода подряд в блоках своих строителей — пауза этой монеты у кошелька {pause} с", miss.ticker);
    ctx.log(Level::Warn, "send.private_miss_pause", text.clone(), None).await;
    stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.private_miss_pause".into(), text });
}
