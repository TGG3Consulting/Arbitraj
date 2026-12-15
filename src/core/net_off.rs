//! Файл: core/net_off.rs
//! Что делает: решение 536 (шаг 10 плана сетей; решение 516 п. 3, 517 п. 4) — выключенная сеть = её бота нет.
//! Выключатель сети — venue.enabled площадки DEX сети (на вкладке сети; то же понятие, что «DEX в игре», решение 489).
//! Что гаснет и чем (без перезапуска процесса — по механизму решений 196 и 489):
//! - новые сделки сети: монет сети нет (net_chain.rs others, registry_chains.rs), циклов нет (cycle_watch.rs);
//! - подписка и задачи площадки DEX сети: пересборка отдаёт ей пустой список (subscribe.rs → feed_hold.rs), адаптер
//!   по пустому списку останавливает все задачи подписки — пулы, узел, кошельки, книги (venues/bsc_dex/resubscribe.rs
//!   stop); сверка балансов (reconcile.rs) и циклы — только включённые площадки;
//! - биржи только этой сети (venue.account_chain = сеть, решение 534; новая база): live = нет — подписки, опроса
//!   справочника сетей, делистингов, прогрева адресов и сверки нет (rebuild.rs, registry_sync.rs, delist.rs,
//!   deposit_warm.rs, reconcile.rs); биржа без привязки общая для сетей и работает;
//! - уведомления сети: событий нет (нет сделок, сверки, стопа по лимиту дня — daily_net.rs пропускает выключенную).
//!
//! Идущие сделки сети (решение 517 п. 4) не бросаются: сеть держат её сделки (net_hold.rs, feed_hold.rs) — поток,
//! записи сети и биржи сети живут до их конца, потом сеть гаснет сама. Включение (venue.enabled = да) — подписка
//! поднимается без перезапуска (feed_live.rs revive). Объект адаптера в реестре шлюза остаётся без задач и соединений
//! (учёт и история сети — «DEX реестра», chain.rs); убрать площадку из процесса совсем — dex.venues и перезапуск (531).
//! Старая база (живая база BSC): ничего не меняется — off всегда «нет», live = venue.enabled (как раньше).
//! Кто вызывает: chain_run.rs (set), risk.rs (snapshot — mark_view), daily_net.rs (check, refresh), rebuild.rs,
//! registry_sync.rs, reconcile.rs, delist.rs, deposit_warm.rs (live), rebuild.rs watch_settings (on_setting).
//! От чего зависит: chain.rs, chain_run.rs, chain_play.rs, cex_account.rs, feed_hold.rs, net_hold.rs, net_limits.rs,
//! registry_sync.rs, daily_venue.rs.
//! Настройки: venue.enabled (площадки DEX сети), venue.account_chain (биржи) — только чтение.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::core::types::{ChainId, VenueId};
use crate::settings::live::Change;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::chain_run::ChainRun;
use super::engine::Core;

/// Что делает: площадки DEX реестра сети `c` (по dex.chain). Принимает: ядро, сеть. Ошибок нет.
fn dexes_of(core: &Core, c: &ChainId) -> Vec<VenueId> {
    let s = &core.inner.deps.settings;
    super::chain::dexes(core)
        .into_iter()
        .filter(|v| super::chain::chain_at(s, v).as_ref() == Ok(c))
        .collect()
}

/// Что делает: сеть выключена — новая база, у сети есть площадка DEX реестра и ни одна не включена (venue.enabled).
/// Принимает: ядро, сеть. Возвращает: да/нет; старая база — всегда нет (как раньше). Ошибок нет.
pub fn off(core: &Core, c: &ChainId) -> bool {
    if !super::net_limits::on(core) {
        return false;
    }
    let mine = dexes_of(core, c);
    !mine.is_empty() && !mine.iter().any(|v| super::registry_sync::enabled(core, v))
}

/// Что делает: выключенные сети среди сетей кнопок (chain_run::chains). Принимает: ядро. Ошибок нет.
pub fn off_set(core: &Core) -> BTreeSet<String> {
    super::chain_run::chains(core)
        .into_iter()
        .filter(|c| off(core, c))
        .map(|c| c.0)
        .collect()
}

/// Что делает: почему сеть не торгует, если выключена (плашка, итог дня). Без замков сделок: зовётся и из снимка риска
/// (risk::snapshot — его публикуют под чужими замками). Ошибок нет.
pub fn why() -> String {
    "сеть выключена (venue.enabled = нет у площадки DEX сети): новых сделок нет, подписки, задач, соединений и \
     уведомлений сети нет; идущие сделки сети доводятся до конца, потом сеть гаснет (решение 517 п. 4); включить — \
     venue.enabled = да на вкладке сети, без перезапуска (решение 536)"
        .to_string()
}

/// Что делает: отказ кнопок «Старт / Стоп <сеть>» выключенной сети. Принимает: сеть. Ошибок нет.
pub fn refuse(c: &ChainId) -> String {
    format!("Сеть {c}: {}", why())
}

/// Что делает: сети кнопок, которые включены (для chain_run::apply). Принимает: ядро, все сети кнопок.
/// Возвращает: включённые. Ошибки: текст — включённых меньше двух, а сетей кнопок больше (выключенные есть):
/// запуск и остановка — общими «Старт» / «Стоп».
pub fn running_set(core: &Core, all: &[ChainId]) -> Result<Vec<ChainId>, String> {
    let on: Vec<ChainId> = all.iter().filter(|c| !off(core, c)).cloned().collect();
    if on.len() < 2 && on.len() < all.len() {
        let list: Vec<&str> = on.iter().map(ChainId::as_str).collect();
        return Err(format!(
            "включена одна сеть ({}) — остальные выключены (venue.enabled = нет у их площадок DEX): запуск и \
             остановка — кнопками «Старт» / «Стоп»",
            list.join(", ")
        ));
    }
    Ok(on)
}

/// Что делает: строки сетей для плашки — выключенная сеть «выключена», не торгует, причина. Принимает: ядро, строки
/// (chain_run::view). Ошибок нет.
pub fn mark_view(core: &Core, rows: &mut [ChainRun]) {
    for row in rows.iter_mut() {
        let c = ChainId(row.id.clone());
        if off(core, &c) {
            row.off = true;
            row.running = false;
            row.why = Some(why());
        }
    }
}

/// Что делает: биржа только выключенной сети — новая база, venue.account_chain = сеть, этой сети нет в игре (ни одна её
/// площадка DEX не включена и сделки сеть не держат, chain_play.rs), а саму биржу не держат идущие сделки (feed_hold.rs).
/// Принимает: ядро, площадку. Возвращает: да/нет; старая база и биржа без привязки — нет. Ошибок нет. Вызывать вне замка
/// видов площадок (active_dexes его берёт).
pub fn cex_gone(core: &Core, v: &VenueId) -> bool {
    let s = &core.inner.deps.settings;
    let Some(c) = super::cex_account::of(s, v) else {
        return false;
    };
    if !super::feed_hold::holders(core, v).is_empty() {
        return false;
    }
    !super::chain_play::active_dexes(core)
        .iter()
        .any(|d| super::chain::chain_at(s, d).as_ref() == Ok(&c))
}

/// Что делает: площадка работает в фоне (подписка, опросы, сверка) — venue.enabled = да и не биржа выключенной сети.
/// Принимает: ядро, площадку. Ошибок нет. Старая база — то же, что registry_sync::enabled.
pub fn live(core: &Core, v: &VenueId) -> bool {
    super::registry_sync::enabled(core, v) && !cex_gone(core, v)
}

/// Что делает: изменение venue.enabled площадки DEX (новая база) — запись журнала core.net_off «сеть выключена /
/// включена» и плашка «Управление» сразу. Подписку снимает и поднимает пересборка (rebuild.rs, feed_live.rs).
/// Принимает: ядро, изменение. Ошибок нет.
pub fn on_setting(core: &Core, c: &Change) {
    if c.name != "venue.enabled" || !super::net_limits::on(core) {
        return;
    }
    let Scope::Venue(id) = &c.scope else { return };
    if !super::daily_venue::is_dex(core, id) {
        return;
    }
    let on = c.new.as_ref().and_then(Value::as_bool).unwrap_or(false);
    let was = c.old.as_ref().and_then(Value::as_bool).unwrap_or(false);
    if on == was {
        return;
    }
    let core = core.clone();
    let v = VenueId(id.clone());
    tokio::spawn(async move {
        let s = &core.inner.deps.settings;
        let net = super::chain::chain_at(s, &v).map_or_else(|_| v.0.clone(), |c| c.0);
        let text = if on {
            format!(
                "Сеть {net} включена ({}: venue.enabled = да) — подписка, задачи и соединения узла сети поднимаются без \
                 перезапуска процесса (решения 196, 536)",
                v.0
            )
        } else if super::net_hold::holds_net_any(&core, &v) {
            format!(
                "Сеть {net} выключена ({}: venue.enabled = нет): новых сделок сети нет; идущие сделки сети доводятся до \
                 конца (решение 517 п. 4), потом подписка, задачи и соединения узла сети снимаются сами (решения 196, \
                 489, 536)",
                v.0
            )
        } else {
            format!(
                "Сеть {net} выключена ({}: venue.enabled = нет): идущих сделок нет — подписка, задачи и соединения узла \
                 сети снимаются, биржи только этой сети (venue.account_chain) не опрашиваются, уведомлений сети нет \
                 (решение 536)",
                v.0
            )
        };
        core.inner
            .deps
            .log(Level::Info, "core.net_off", Some(&v.0), text, None)
            .await;
        super::risk::publish(&core);
    });
}
