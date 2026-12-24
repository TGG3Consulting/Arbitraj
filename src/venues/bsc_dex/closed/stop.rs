//! Файл: venues/bsc_dex/closed/stop.rs
//! Что делает: решение 627 — когда закрытая покупка этой монеты этим кошельком не начинается. (1) Прошлая покупка вошла
//! после закрытия сделки (closed/watch.rs): деньги потрачены, в учёте их нет — стоп до ответа человека. Стоп — настройка
//! монеты coin.late_buy с текстом «кошелёк <id>: …»: видна на экране «Монеты», переживает перезапуск; человек разобрался —
//! снимает стоп там же. Действует на все покупки площадки (venue.rs trade_logs), пауза (2) — только на закрытые. (2) send.private_miss_max невходов подряд — пауза покупок монеты на send.private_miss_pause_s; вошла — счёт с нуля. Ядро
//! невходы ошибками подряд не считает (core/risk_count.rs), поэтому предел свой. Считаются только блоки своих строителей:
//! чужой блок ничего не говорит о нашей покупке. Не заданы обе — предела нет.
//! Продаж ни то, ни другое не касается.
//! Кто вызывает: venue.rs (late), closed/{path, send, watch}.rs. Память и причины — gateway/private_miss.rs: по ним же ядро
//! не берёт монету в сделку (core/private_buy_gate.rs). От чего зависит: gateway/private_miss.rs, settings/store.rs, closed/guard.rs (builder_of), send/stats.rs.
//! Настройки: coin.late_buy [монета] (пишет), send.private_miss_max, send.private_miss_pause_s [площадка].

use std::time::Duration;

use serde_json::json;

use crate::core::coin_key::scope_id;
use crate::core::types::{Asset, Side, TradeRequest};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::private_miss::{HOW, LATE, Who};
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::send::stats::Stats;
use super::super::wallet::closed_row::Miss;
use super::guard;

/// Кто пишет настройку (журнал настроек).
const BY: &str = "защита решения 627: покупка вошла после закрытия сделки";

/// Чья покупка: площадка и кошелёк окружения, монета.
fn who<'a>(ctx: &'a Ctx, coin: &'a str) -> Who<'a> {
    Who { venue: ctx.place.id, account: ctx.account.as_deref(), coin }
}

/// Не стоит ли покупка монеты после поздно вошедшей — любым исполнителем, в том числе по подписанным котировкам: монеты уже
/// куплены. Только Ethereum. Ошибки: NotApplicable с причиной — ничего не отправлено, ошибкой площадки не считается.
pub fn late(ctx: &Ctx, req: &TradeRequest) -> GatewayResult<()> {
    if req.side != Side::Buy || !super::builders::here(ctx) {
        return Ok(());
    }
    match who(ctx, &scope_id(&req.asset)).late(&ctx.settings, &req.asset.ticker) {
        Some(why) => Err(ctx.err(ErrorCode::NotApplicable, why)),
        None => Ok(()),
    }
}

/// Не на паузе ли закрытые покупки монеты после невходов. Ошибки: как late.
pub fn paused(ctx: &Ctx, asset: &Asset) -> GatewayResult<()> {
    match who(ctx, &scope_id(asset)).paused(&asset.ticker) {
        Some(why) => Err(ctx.err(ErrorCode::NotApplicable, why)),
        None => Ok(()),
    }
}

/// Ставит стоп покупок монеты этим кошельком. Возвращает: что сказать человеку (пусто — не покупка монеты). Ошибок нет.
pub async fn put(ctx: &Ctx, miss: &Miss) -> String {
    if miss.coin.is_empty() {
        return String::new();
    }
    let scope = Scope::Coin(miss.coin.clone());
    let mut text = format!("{}сделка {}, tx {:#x}", who(ctx, &miss.coin).mark(), miss.deal, miss.hash);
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
    who(ctx, coin).bought();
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
    let (n, stopped) = who(&ctx, &miss.coin).miss(max, Duration::from_secs(pause));
    if !stopped {
        return;
    }
    let text = format!("Покупки {}: {n} невхода подряд в блоках своих строителей — пауза этой монеты у кошелька {pause} с", miss.ticker);
    ctx.log(Level::Warn, "send.private_miss_pause", text.clone(), None).await;
    stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.private_miss_pause".into(), text });
}
