//! Файл: venues/bsc_dex/pools/v4_native_stamp.rs
//! Что делает: решение 584 — строка ключа графа для нативного Uniswap V4 (pools/graph_cache.rs graph_settings): DEX с
//! dex.v4_native_exec = да (пересчёт раз на поколение настроек, как dex_off.rs) и, если такие есть, исполнители кошельков
//! площадки (exec_info: адрес и версия; у кошелька с заёмщиком — и исполнитель заёмщика, и собственный) — смена включателя или переразмещение исполнителя (v7) будит пересборку графа
//! (таблица гонок design.md §6: «граф собран при старом S / venue_v7»). Нет DEX с S — пусто: граф как в 583.
//! В ключе и G_rec этих DEX и готовность исполнителей v7 (фоновая сверка — exec/native_warm.rs).
//! Кто вызывает: pools/graph_cache.rs (graph_settings).
//! От чего зависит: pools/v4_native_gate.rs (SWITCH), settings (Store::all, generation, same), settings/accounts.
//! Настройки: dex.v4_native_exec [DEX] — только чтение.

use std::sync::Mutex;

use crate::settings::accounts::ROW_DEX_DEX;
use crate::settings::scope::Scope;
use crate::settings::store::Store;

use super::super::ctx::Ctx;
use super::v4_native_gate::SWITCH;

/// Память строки DEX с S = да: хранилище, поколение настроек, строка (пересчёт — при смене поколения, как dex_off.rs).
static LAST: Mutex<Option<(Store, u64, String)>> = Mutex::new(None);

/// Что делает: строка ключа графа — DEX с S = да (id через запятую) и, если такие есть, исполнители кошельков площадки
/// (id:адрес:версия). Нет DEX с S — пусто (граф как в 583). Ошибок нет.
pub fn stamp(ctx: &Ctx) -> String {
    let on = switched_ids(ctx);
    if on.is_empty() {
        return on;
    }
    // G_rec становится «да» только после чтения кода роутера (v4_native_ur::warm в фоне): граф, собранный до этого, держит
    // нативные пулы закрытыми — состояние G_rec каждой DEX с S тоже в ключе.
    let rec: String = on.split(',').map(|id| if super::v4_native_ur::rec_id(ctx, id) { '1' } else { '0' }).collect();
    let acc = ctx.settings.accounts();
    let mut ids: Vec<String> = acc.rows_at(ctx.place.id).into_iter().map(|(_, w)| w).collect();
    ids.extend(acc.list_at(ROW_DEX_DEX, ctx.place.id));
    ids.sort();
    ids.dedup();
    let wallets: Vec<String> = ids
        .iter()
        .map(|id| {
            // Критик 584 (М3): у кошелька с заёмщиком exec_info — исполнитель заёмщика; собственный (convert) — тоже в ключ.
            let mut w = ctx.with_account(id);
            // Д4: исполнитель v7 допускается к нативному шагу после фоновой сверки — она тоже в ключе.
            let of = |w: &Ctx| (w.exec_info(), super::super::exec::executor::onchain::ready_v7(w));
            let first = of(&w);
            w.convert = !w.convert;
            format!("{id}:{first:?}:{:?}", of(&w))
        })
        .collect();
    format!("{on}|{rec}|{}", wallets.join(","))
}

/// Что делает: id DEX с S = да через запятую (память — на поколение настроек). Ошибок нет.
pub fn switched_ids(ctx: &Ctx) -> String {
    let generation = ctx.settings.generation();
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    match last.as_ref() {
        Some((s, g, text)) if *g == generation && s.same(&ctx.settings) => text.clone(),
        _ => {
            let mut ids: Vec<String> = ctx
                .settings
                .all()
                .into_iter()
                .filter_map(|(n, scope, v)| match scope {
                    Scope::Dex(id) if n == SWITCH && v.as_bool() == Some(true) => Some(id),
                    _ => None,
                })
                .collect();
            ids.sort();
            ids.dedup();
            let text = ids.join(",");
            *last = Some((ctx.settings.clone(), generation, text.clone()));
            text
        }
    }
}
