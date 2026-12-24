//! Файл: core/cycle_errors.rs
//! Что делает: решения 567 (С10, К8) и 638-2 — ошибка цикла любого режима (заём, кошелёк) после отправки (вместо
//! rules_apply::on_error): журнал core.op_error и событие ошибки — те же, что у on_error_as (rules_apply.rs event_of,
//! tg_error); счёт «ошибок подряд» — по ключу КОШЕЛЬКА цикла (wallet_pause::key), своя память; успех цикла обнуляет; при
//! risk.max_errors_in_row (значение площадки) — пауза кошелька (Risk.wallet_paused, причина начинается с WHY) и
//! risk.stop с кнопкой «Снять паузу кошелька». Откат в блоке (S8b) ещё ставит паузу ключа цикла (cycle_pause.rs).
//! Исход неизвестен — как у любой транзакции кошелька: on_error_as с кошельком цикла (пауза кошелька, решение 496).
//! Площадка DEX и её счётчик errors_in_row (risk.rs) не трогаются (С10). Пауза снимается человеком или автоснятием
//! сверки (reconcile_wallet.rs maybe_lift — свой текст по префиксу WHY). Предел утечки газа за день задаёт дневной
//! лимит Т3 (day_reserve.rs, risk_ready), а max_errors_in_row — частоту остановок внутри дня.
//! Решение 638-2 (правило владельца: DEX ↔ DEX не связан с биржами, одна сделка не влияет на другие): до него режим кошелька
//! шёл в on_error площадки — серия откатов кругов ставила на паузу и сделки «биржа ↔ DEX», а успех круга обнулял их счёт
//! ошибок. Правила шлюза «стоп площадка» и «стоп всё» к ошибкам кругов поэтому не применяются. Паузу после откатов читают
//! только круги: стоит кошелёк и в строке биржи — её сделки идут (wallet_causes::seen). «Исход неизвестен» — общая: занят nonce.
//! Решение 638-3: «не вошла в блок» (TxNotIncluded) любого канала — ни отката, ни газа (решение 497): пауза только этого круга, счёт
//! не меняется. Решение 638-4: пауза кошелька снята человеком или сверкой — счёт с нуля (forget), иначе её вернул бы первый откат.
//! Кто вызывает: core/cycle_deal.rs (sent_failed, done, ok), core/cycle_outcome.rs (missed — исход выяснен позже).
//! От чего зависит: rules_apply.rs (on_error_as, event_of, tg_error), wallet_pause.rs, cycle_pause.rs, risk.rs (publish),
//! cycle_outcome.rs (OP), deps.rs (журнал, уведомления).
//! Настройки: risk.max_errors_in_row [площадка DEX] (не задана — счёт идёт, паузы нет), signal.route_cooldown_s (через
//! cycle_pause.rs).

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::json;

use crate::core::types::{DexAccountId, DexCycle, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, lk};
use super::wallet_pause::WalletPause;

/// Начало причины паузы кошелька после серии откатов циклов (автоснятие сверки пишет по нему свой текст).
pub const WHY: &str = "откаты циклов подряд";

/// Память: ключ кошелька цикла → ошибок подряд.
#[derive(Default)]
pub struct Errors(Mutex<HashMap<String, u64>>);

/// Что делает: ошибка цикла после отправки (см. шапку). Принимает: ядро, сделку (кошелёк — её счёт), ключ
/// цикла, ошибку. Ошибок нет.
pub async fn on_failed(core: &Core, deal: &Deal, cycle_key: &str, e: &GatewayError) {
    let v = deal.direction.buy_on.clone();
    let acc = deal.dex_account.clone();
    if e.code == ErrorCode::OutcomeUnknown {
        let who = super::rules_apply::Who {
            acc: acc.as_ref(),
            exit: false,
            polled: true,
        };
        let op = super::cycle_outcome::OP;
        let _ = super::rules_apply::on_error_as(core, op, &v, who, Some(&deal.id), e, 1).await;
        return;
    }
    let deps = &core.inner.deps;
    let op = super::cycle_outcome::OP;
    let text = format!("{op} на {}: {} ({:?})", v.0, e.message, e.code);
    let data = json!({ "deal": deal.id, "error": e });
    deps.log(Level::Error, "core.op_error", Some(&v.0), &text, Some(data))
        .await;
    if let Some(code) = super::rules_apply::event_of(e.code) {
        let tg = super::rules_apply::tg_error(code, op, &v, Some(&deal.id), e).render();
        deps.notify(code, Some(&v.0), &tg).await;
    }
    if e.code == ErrorCode::SwapReverted {
        super::cycle_pause::put(core, cycle_key);
    }
    // Решения 627 (Р8), 638-3: круг не вошёл — ни отката, ни газа: счёт подряд не растёт и не обнуляется.
    if missed(core, &v, cycle_key, e) {
        return;
    }
    let Some(w) = acc else { return };
    let id = super::wallet_pause::key(core, &v, &w.0);
    let n = {
        let mut m = lk(&core.inner.cycles.errors.0);
        let n = m.entry(id.clone()).or_default();
        *n += 1;
        *n
    };
    let max = deps.settings.integer("risk.max_errors_in_row", at(&v));
    if max.is_ok_and(|m| n >= m) {
        pause(core, &v, &w.0, &id, n).await;
    }
}

/// Что делает: решения 627 (К13), 638-3 — круг любого режима не вошёл в блок: пауза этого круга; у закрытого — ещё и счёт невходов
/// (cycle_pause.rs miss), у открытого — только signal.route_cooldown_s. Без паузы он уходил бы снова на каждом сигнале и каждый раз занимал кошелёк на время блока, а продажи ждали бы. Откат в блоке —
/// счёт невходов с нуля. Принимает: ядро, площадку, ключ цикла, ошибку. Возвращает: невход ли это. Ошибок нет.
pub fn missed(core: &Core, v: &VenueId, cycle_key: &str, e: &GatewayError) -> bool {
    if crate::settings::closed_channels::missed(&v.0, e) {
        super::cycle_pause::miss(core, v, cycle_key);
    } else if e.code == ErrorCode::TxNotIncluded {
        super::cycle_pause::put(core, cycle_key);
    } else if e.code == ErrorCode::SwapReverted {
        super::cycle_pause::landed(core, cycle_key);
    }
    e.code == ErrorCode::TxNotIncluded
}

/// Что делает: цикл исполнен — невходы подряд этого круга и ошибки кошелька (ok) с нуля. Принимает: ядро, площадку,
/// цикл, кошелёк сделки. Ошибок нет.
pub fn done(core: &Core, v: &VenueId, c: &DexCycle, wallet: Option<&DexAccountId>) {
    super::cycle_pause::landed(core, &super::cycle_state::key(c));
    ok(core, v, wallet);
}

/// Что делает: цикл исполнен (или так выяснено позже) — счёт ошибок кошелька обнуляется. Принимает: ядро, площадку, кошелёк сделки.
/// Ошибок нет.
pub fn ok(core: &Core, v: &VenueId, wallet: Option<&DexAccountId>) {
    if let Some(w) = wallet {
        let id = super::wallet_pause::key(core, v, &w.0);
        let mut m = lk(&core.inner.cycles.errors.0);
        m.remove(&id);
    }
}

/// Что делает: решение 638-4 — пауза кошелька снята (человек, сверка): счёт откатов с нуля. Принимает: ядро, ключ паузы. Ошибок нет.
pub fn forget(core: &Core, id: &str) {
    lk(&core.inner.cycles.errors.0).remove(id);
}

/// Ошибок подряд у кошелька (экран, тесты). Принимает: ядро, площадку, id кошелька. Ошибок нет.
pub fn count(core: &Core, v: &VenueId, wallet: &str) -> u64 {
    let id = super::wallet_pause::key(core, v, wallet);
    let m = lk(&core.inner.cycles.errors.0);
    m.get(&id).copied().unwrap_or_default()
}

fn at(v: &VenueId) -> At<'_> {
    At {
        venue: Some(&v.0),
        coin: None,
    }
}

/// Пауза кошелька цикла: другие причины остаются (wallet_causes.rs); risk.stop с кнопкой. Ошибок нет.
async fn pause(core: &Core, v: &VenueId, wallet: &str, id: &str, n: u64) {
    let accounts = core.inner.deps.settings.accounts();
    let name = accounts
        .wallet(wallet)
        .map_or_else(|| wallet.to_string(), |x| x.name);
    let p = WalletPause {
        name: name.clone(),
        venue: v.0.clone(),
        why: format!("{WHY}: {n} (risk.max_errors_in_row)"),
        wallet: wallet.to_string(),
    };
    let fresh = {
        let mut r = lk(&core.inner.risk);
        super::wallet_causes::put(&mut r, id, p.clone())
    };
    if !fresh {
        return;
    }
    super::risk::publish(core);
    let text = format!(
        "Пауза: {} ({}, {id}) — {n} откатов циклов подряд (risk.max_errors_in_row). Новые круги этим кошельком не \
         начинаются; сделки с биржами и другие кошельки работают, площадка не на паузе. Снимется человеком или сверкой балансов",
        p.who(),
        v.0
    );
    let deps = &core.inner.deps;
    deps.log(Level::Warn, "core.control", Some(&v.0), &text, None)
        .await;
    let acts = vec![crate::notify::acts::resume_wallet(id, &name)];
    deps.notify_acts("risk.stop", Some(&v.0), &text, acts).await;
}
