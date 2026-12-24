//! Файл: core/deposit_unread_open.rs
//! Что делает: решение 562, самоснятие паузы «запись депозита не разобрана» (auto_pause::Kind::DepositUnread; судья
//! §9, Тигран 16.12: «сейчас! точечным фиксом осторожно!»). Учёт по площадке-получателю: какие переводы поставили (или
//! подтвердили) паузу — нормализованный хеш (gateway/tx_hash.rs norm) → ID сделки. Перевод зачислен (любым путём —
//! все они идут через transfer_credit::done) — убирается из учёта; учёт опустел и отметка площадки всё ещё
//! DepositUnread — пауза снимается. Отметка другая — чужие виды не трогаются: Outcome — наша «прежняя» пауза убирается
//! из outcome_open (после выяснения исхода не вернётся); WithdrawLimit, пауза без отметки — ничего (журнал).
//! Перевод с признаком (б) (карантин монеты, transfer_unread.rs) в учёт не входит и снятию паузы не мешает: это не
//! запись нашего депозита (замечание Д-1 критика). Чистая логика — над Risk под одним замком (как outcome_open.rs);
//! on_credited — та же логика с журналом и Telegram.
//! Кто вызывает: wallet_unread.rs (учёт паузы кошелька, решение 618), transfer_unread.rs (register), transfer_credit.rs (on_credited из done), risk.rs (forget в
//! resume_venue; поле Risk.deposit_unread), тесты.
//! От чего зависит: risk.rs (Risk, publish), auto_pause.rs (Kind), gateway/tx_hash.rs (norm), transfer_credit.rs (Leg),
//! engine.rs, deps.rs, notify (human).
//! Настройки: нет.

use std::collections::{BTreeMap, BTreeSet};

use crate::core::types::VenueId;
use crate::gateway::tx_hash;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::auto_pause::Kind;
use super::engine::{Core, lk};
use super::risk::Risk;
use super::transfer_credit::Leg;

/// Учёт одной площадки-получателя.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Open {
    /// Незачисленные переводы, поставившие (или подтвердившие) паузу: нормализованный хеш → ID сделки.
    pub waiting: BTreeMap<String, String>,
    /// Все сделки, чьи переводы ставили паузу с момента её постановки (для текста при снятии).
    pub deals: BTreeSet<String>,
}

/// Чем кончилось зачисление перевода для паузы.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lift {
    /// Пауза DepositUnread снята: все переводы-причины зачислены (их сделки).
    Lifted { deals: Vec<String> },
    /// Пауза держится: ещё не зачислено переводов.
    Kept { left: usize },
    /// Наша часть снята, но площадка стоит по другой причине (вид отметки; None — пауза без отметки или паузы нет).
    Other {
        deals: Vec<String>,
        kind: Option<Kind>,
    },
    /// Перевода в учёте нет (пауза не от него, уже снята человеком или повторный вызов).
    Gone,
}

/// Перевод поставил (или подтвердил) паузу (а). Вызывать под тем же замком, сразу после auto_pause::pause_venue.
/// Принимает: состояние риска, площадку-получателя, хеш перевода, ID сделки. Ошибок нет.
pub fn register(r: &mut Risk, v: &VenueId, tx: &str, deal: &str) {
    let o = r.deposit_unread.entry(v.clone()).or_default();
    o.waiting.insert(tx_hash::norm(tx), deal.to_string());
    o.deals.insert(deal.to_string());
}

/// Перевод зачислен: убрать из учёта; учёт опустел и отметка площадки — DepositUnread → пауза снята (venue_paused и
/// venue_auto; счётчик ошибок подряд не наш — не трогается). Отметка Outcome — наша «прежняя» пауза убирается из
/// outcome_open. Принимает: состояние риска, площадку, хеш перевода. Возвращает: Lift. Ошибок нет.
pub fn credited(r: &mut Risk, v: &VenueId, tx: &str) -> Lift {
    let Some(o) = r.deposit_unread.get_mut(v) else {
        return Lift::Gone;
    };
    if o.waiting.remove(&tx_hash::norm(tx)).is_none() {
        return Lift::Gone;
    }
    if !o.waiting.is_empty() {
        return Lift::Kept {
            left: o.waiting.len(),
        };
    }
    let deals: Vec<String> = o.deals.iter().cloned().collect();
    r.deposit_unread.remove(v);
    let kind = r.venue_auto.get(v).map(|m| m.kind);
    match kind {
        Some(Kind::DepositUnread) => {
            r.venue_paused.remove(v);
            r.venue_auto.remove(v);
            Lift::Lifted { deals }
        }
        Some(Kind::Outcome) => {
            if let Some(o) = r.outcome_open.get_mut(v)
                && o.prior
                    .as_ref()
                    .is_some_and(|(_, m)| m.as_ref().is_some_and(|m| m.kind == Kind::DepositUnread))
            {
                o.prior = None;
            }
            Lift::Other { deals, kind }
        }
        _ => Lift::Other { deals, kind },
    }
}

/// Человек снял паузу площадки — учёт снят (risk::resume_venue). Принимает: состояние риска, площадку. Ошибок нет.
pub fn forget(r: &mut Risk, v: &VenueId) {
    r.deposit_unread.remove(v);
}

/// Что делает: перевод зачислен (transfer_credit::done) — снять паузу, если это последний перевод-причина; журнал и
/// Telegram (risk.auto_resumed) при снятии, строка журнала — если пауза держится или стоит по другой причине.
/// Принимает: ядро, перевод. Ошибок нет.
pub async fn on_credited(core: &Core, leg: &Leg<'_>) {
    // Решение 618: пауза кошелька-получателя DEX — тот же учёт под ключом кошелька (wallet_unread.rs).
    super::wallet_unread::on_credited(core, leg).await;
    let lift = credited(&mut lk(&core.inner.risk), leg.to, &leg.tx);
    let deps = &core.inner.deps;
    let to = h::venue(&leg.to.0);
    let text = match &lift {
        Lift::Gone => return,
        Lift::Kept { left } => format!(
            "{}: перевод {} на {to} зачислен, пауза «запись депозита не разобрана» держится: ещё переводов {left} \
             (решение 562)",
            leg.deal, leg.asset.ticker
        ),
        Lift::Other { deals, kind } => format!(
            "{}: перевод {} на {to} зачислен — все переводы, ставившие паузу «запись депозита не разобрана» (сделки {}), \
             зачислены; площадка стоит на паузе по другой причине ({}) — её бот не снимает (решение 562)",
            leg.deal,
            leg.asset.ticker,
            deals.join(", "),
            kind.map_or_else(|| "без отметки бота".to_string(), |k| format!("{k:?}"))
        ),
        Lift::Lifted { deals } => {
            super::risk::publish(core);
            let t = format!(
                "Пауза площадки {to} снята автоматически: перевод сделки {} зачислен; паузу «запись депозита не \
                 разобрана» ставили переводы сделок {} — все зачислены (решение 562)",
                leg.deal,
                deals.join(", ")
            );
            deps.log(Level::Info, "core.control", Some(&leg.to.0), &t, None)
                .await;
            let tg = h::Msg::new(h::OK, format!("{to} снова торгует"))
                .kv("Была пауза", "запись депозита не разобрана")
                .line(format!(
                    "Переводы сделок {} зачислены — бот снял паузу сам",
                    deals.join(", ")
                ))
                .id(leg.deal)
                .render();
            deps.notify("risk.auto_resumed", Some(&leg.to.0), &tg).await;
            return;
        }
    };
    deps.log(
        Level::Info,
        "core.transfer_unread",
        Some(&leg.to.0),
        &text,
        None,
    )
    .await;
}
