//! Файл: core/rules_stop_net.rs
//! Что делает: решение 536 (шаг 10 плана сетей; ответ техлида на вопрос шага 9 №2 — вариант «Б») — правило шлюза
//! «стоп всё» от ошибки площадки DEX одной сети в процессе с несколькими сетями (новая база, daily_net::many)
//! останавливает только её сеть: Risk.chain_off (как «Стоп <сеть>», решение 432) с отметкой Risk.chain_rule — новые
//! сделки сети не начинаются, идущие доводятся, другие сети торгуют; уведомление risk.stop «Сеть X остановлена».
//! Снимает сам auto_resume.rs (как «стоп всё», решение 225): проверка подключения площадки — «Подключено» → сеть снова
//! торгует (только если стоп сети всё ещё этот — причина в chain_off та же); раньше — «Старт <сеть>» или общий «Старт».
//! Сеть уже стояла (человек, лимит дня) — состояние не меняется, только журнал и уведомление.
//! Решение 538: так же — ошибка биржи с аккаунтом одной сети (venue.account_chain = сеть процесса, решение 534) — стоп
//! только сети аккаунта; снятие тем же путём.
//! Общий «стоп всё» процесса остаётся (rules_stop.rs stop_all): ошибка биржи без venue.account_chain (аккаунт общий для
//! сетей) или с сетью не из процесса, площадки в процессе с одной сетью, старая база (живая база BSC) — всё как раньше,
//! байт в байт.
//! Кто вызывает: rules_stop.rs (stop_all → stop), auto_resume.rs (round → marks, lift).
//! От чего зависит: chain.rs (chain_at), chain_run.rs (chains), cex_account.rs (of), daily_net.rs (many),
//! daily_venue.rs (is_dex), risk.rs, deps.rs, notify/human.
//! Настройки: нет своих (venue.account_chain — только чтение; risk.auto_resume_check_s — через auto_resume.rs).

use crate::core::types::{ChainId, VenueId};
use crate::gateway::errors::GatewayError;
use crate::notify::human::{self as h, Msg};
use crate::storage::journal::Level;

use super::engine::{Core, lk};

/// Что делает: сеть площадки, если ошибка останавливает только её (новая база, сетей несколько): площадка DEX — её
/// dex.chain (решение 536); биржа — venue.account_chain, если эта сеть есть в процессе (решение 538). Принимает: ядро,
/// площадку. Возвращает: (сеть, биржа ли) или None — общий «стоп всё». Ошибок нет.
fn net_of(core: &Core, venue: &VenueId) -> Option<(ChainId, bool)> {
    if !super::daily_net::many(core) {
        return None;
    }
    let s = &core.inner.deps.settings;
    if super::daily_venue::is_dex(core, &venue.0) {
        return super::chain::chain_at(s, venue).ok().map(|c| (c, false));
    }
    super::cex_account::of(s, venue)
        .filter(|c| super::chain_run::chains(core).contains(c))
        .map(|c| (c, true))
}

/// Что делает: «стоп всё» по ошибке площадки DEX сети или биржи с аккаунтом сети — стоп только этой сети (шапка).
/// Принимает: ядро, № правила, операцию, площадку, сделку, ошибку. Возвращает: true — сделано (общий «Стоп» не
/// ставится); false — общий, как раньше. Ошибок нет.
pub(super) async fn stop(
    core: &Core,
    rule: i64,
    op: &str,
    venue: &VenueId,
    deal: Option<&str>,
    err: &GatewayError,
) -> bool {
    let Some((c, cex)) = net_of(core, venue) else {
        return false;
    };
    let why = format!("правило шлюза №{rule}: {:?} на {}", err.code, venue.0);
    let fresh = {
        let mut r = lk(&core.inner.risk);
        let fresh = !r.chain_off.contains_key(&c.0);
        if fresh {
            r.chain_off.insert(c.0.clone(), why.clone());
            r.chain_rule
                .insert(c.0.clone(), (venue.clone(), why.clone()));
        }
        fresh
    };
    super::risk::publish(core);
    let deps = &core.inner.deps;
    let log = if fresh {
        let basis = if cex {
            "решение 538: ошибка биржи с аккаунтом сети (venue.account_chain) останавливает только её сеть"
        } else {
            "решение 536: ошибка площадки DEX сети останавливает только её сеть"
        };
        format!("Сеть {c}: стоп — {why} ({basis})")
    } else {
        let n = if cex { 538 } else { 536 };
        format!("Сеть {c} уже стоит — {why}: состояние не меняется (решение {n})")
    };
    deps.log(Level::Info, "core.control", Some(&venue.0), &log, None)
        .await;
    let note = if fresh {
        "Другие сети торгуют. Снимется сама: бот проверяет подключение площадки (risk.auto_resume_check_s), \
         «Подключено» — сеть снова торгует"
    } else {
        "Сеть уже стояла — её стоп не меняется. Другие сети торгуют"
    };
    let tg = Msg::new(h::STOP, format!("Сеть {c} остановлена"))
        .line(format!("Ошибка на {}: {op}", h::venue(&venue.0)))
        .line(if cex {
            format!("Аккаунт биржи — сети {c} (venue.account_chain)")
        } else {
            String::new()
        })
        .reason(&err.message)
        .kv("Сработало", format!("правило шлюза №{rule}"))
        .line(note)
        .todo(format!(
            "разобраться с причиной, затем «Старт {c}» на экране «Управление»"
        ))
        .id(deal.unwrap_or_default())
        .render();
    deps.notify_acts("risk.stop", Some(&venue.0), &tg, Vec::new())
        .await;
    true
}

/// Что делает: сети, остановленные правилом, — для проверки подключения (auto_resume.rs). Принимает: ядро.
/// Возвращает: (сеть, площадка, причина). Ошибок нет.
pub(super) fn marks(core: &Core) -> Vec<(String, VenueId, String)> {
    lk(&core.inner.risk)
        .chain_rule
        .iter()
        .map(|(c, (v, why))| (c.clone(), v.clone(), why.clone()))
        .collect()
}

/// Что делает: площадка сети «Подключено» — снять стоп сети, если он всё ещё этот (иначе только убрать отметку).
/// Принимает: ядро, сеть, площадку, причину отметки, подробности проверки. Ошибок нет.
pub(super) async fn lift(core: &Core, c: &str, v: &VenueId, why: &str, details: &str) {
    let lifted = {
        let mut r = lk(&core.inner.risk);
        if r.chain_rule.get(c).map(|(_, w)| w.as_str()) != Some(why) {
            return;
        }
        r.chain_rule.remove(c);
        let same = r.chain_off.get(c).map(String::as_str) == Some(why);
        if same {
            r.chain_off.remove(c);
        }
        same
    };
    if !lifted {
        return;
    }
    super::risk::publish(core);
    let deps = &core.inner.deps;
    let t = format!(
        "Сеть {c}: стоп по правилу шлюза снят сам — {} Подключено ({details}) (решения 225, 536)",
        h::venue(&v.0)
    );
    deps.log(Level::Info, "core.control", Some(&v.0), &t, None)
        .await;
    let tg = Msg::new(h::OK, format!("Сеть {c} снова торгует"))
        .kv("Был стоп", why)
        .line(format!(
            "Бот сам проверил подключение {} — «Подключено», стоп сети снят",
            h::venue(&v.0)
        ))
        .render();
    deps.notify("risk.auto_resumed", Some(&v.0), &tg).await;
}
