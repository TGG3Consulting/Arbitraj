//! Файл: venues/bsc_dex/send/tip_guard.rs
//! Что делает: решение 497 (spec-K К-2 v7, Р15) — сторож адреса чаевых канала. «Платит» = канал включён и (сохранена
//! матрица и channel.tip_matrix_enabled = да) или (матрицы нет и channel.tip_enabled = да) — то же условие, что
//! send/ready.rs и exec/atomic_tip.rs. Адрес channel.tip_address платящего канала совпадает с адресом другого ПЛАТЯЩЕГО
//! канала — Blocked у всех участников (у разных билдеров разные адреса — чаевые не платятся до исправления адреса по
//! официальной документации); канал готов к отправке, но без чаевых. Неплатящий с тем же адресом — только предупреждение.
//! Смена состояния — журнал и уведомление send.tip_blocked / send.tip_unblocked (Notice ядру) один раз на смену, поле
//! tip_state в статистике канала (экран «Каналы»).
//! Кто вызывает: send/ready.rs (prepare — Blocked → без фиксированных чаевых), exec/atomic_tip.rs (destination),
//! send/mod.rs (select_for — observe).
//! От чего зависит: send/channels.rs, settings, send/stats.rs.
//! Настройки: channel.enabled, channel.tip_enabled, channel.tip_matrix, channel.tip_matrix_enabled, channel.tip_address
//! (читаются, своих нет).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::Address;

use crate::gateway::events::MarketEvent;
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::channels;
use super::stats::Stats;

/// Состояние чаевых канала.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TipState {
    Pays,
    Off,
    Blocked(String),
}

/// Платит ли канал чаевые, и его адрес. Ошибок нет: не задано — не платит.
fn pays(ctx: &Ctx, id: &str) -> Option<Address> {
    let s = Scope::Channel(id.into());
    let st = &ctx.settings;
    let on = st.flag_in("channel.enabled", &s).unwrap_or(false);
    let matrix = st.has_exact("channel.tip_matrix", &s);
    let tips = if matrix {
        st.flag_in("channel.tip_matrix_enabled", &s)
            .unwrap_or(false)
    } else {
        st.flag_in("channel.tip_enabled", &s).unwrap_or(false)
    };
    (on && tips)
        .then(|| st.address_in("channel.tip_address", &s).ok())
        .flatten()
}

/// Билдер канала — хост первой ссылки его официальной документации. ЭВРИСТИКА (аудит 3B B6): явного поля билдера в
/// каталоге каналов (send/channel.rs Channel) нет; записано в DECISIONS. Ошибок нет: ссылок нет — id канала.
fn provider(c: &super::channel::Channel) -> &'static str {
    c.docs
        .first()
        .and_then(|u| u.split("//").nth(1))
        .and_then(|r| r.split('/').next())
        .unwrap_or(c.id)
}

/// Аудит 3B B4: состояния чаевых, посчитанные при поколении настроек (settings.generation): (площадка, канал) →
/// (поколение, состояние). Пересчёт — только после изменения любой настройки, не на каждой отправке.
/// (площадка, канал) → (поколение настроек, состояние).
type Cache = HashMap<(String, String), (u64, TipState)>;

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

/// Что делает: состояние чаевых канала (см. шапку) — из кэша, пока настройки не менялись. Принимает: окружение, id
/// канала. Ошибок нет.
pub fn state(ctx: &Ctx, id: &str) -> TipState {
    let generation = ctx.settings.generation();
    let key = (ctx.venue().0, id.to_string());
    if let Some((g, st)) = CACHE.lock().unwrap_or_else(|p| p.into_inner()).get(&key)
        && *g == generation
    {
        return st.clone();
    }
    let st = compute(ctx, id);
    CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, (generation, st.clone()));
    st
}

/// Состояние чаевых канала заново (перебор каналов). Принимает: окружение, id канала. Ошибок нет.
fn compute(ctx: &Ctx, id: &str) -> TipState {
    let Some(addr) = pays(ctx, id) else {
        return TipState::Off;
    };
    // Каналы одного билдера (у NodeReal — nodereal и nodereal_api: один адрес чаевых) дублем не считаются; билдер — по
    // хосту официальной документации канала (Channel.docs).
    let me = channels::of(ctx).find(|c| c.id == id).map(provider);
    let dup: Vec<&str> = channels::of(ctx)
        .filter(|c| {
            c.tips && c.id != id && Some(provider(c)) != me && pays(ctx, c.id) == Some(addr)
        })
        .map(|c| c.id)
        .collect();
    if dup.is_empty() {
        return TipState::Pays;
    }
    TipState::Blocked(format!(
        "адрес чаевых {addr:#x} совпадает у каналов {id}, {} — у разных билдеров разные адреса; чаевые этих каналов не \
         платятся до исправления channel.tip_address по официальной документации",
        dup.join(", ")
    ))
}

/// Что делает: смена состояния чаевых канала — журнал, уведомление и поле статистики, один раз на смену. Принимает:
/// окружение, статистику, id канала. Ошибок нет.
pub fn observe(ctx: &Ctx, stats: &Stats, id: &str) {
    let now = state(ctx, id);
    let text = match &now {
        TipState::Pays => "платит".to_string(),
        TipState::Off => "выкл".to_string(),
        TipState::Blocked(why) => format!("заблокировано: {why}"),
    };
    let before = stats
        .get(id, crate::core::types::ChannelState::Ready)
        .tip_state;
    if before.as_deref() == Some(text.as_str()) {
        return;
    }
    stats.update(id, |s| s.tip_state = Some(text.clone()));
    let code = match (
        &now,
        before
            .as_deref()
            .is_some_and(|b| b.starts_with("заблокировано")),
    ) {
        (TipState::Blocked(_), _) => "send.tip_blocked",
        (_, true) => "send.tip_unblocked",
        _ => return,
    };
    stats.emit(MarketEvent::Notice {
        venue: ctx.venue(),
        code: code.into(),
        text: format!("Канал {id}: чаевые — {text}"),
    });
}
