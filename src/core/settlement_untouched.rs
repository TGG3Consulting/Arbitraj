//! Файл: core/settlement_untouched.rs.
//! Что делает: сделка денежного круга Base, сорвавшаяся до первого движения денег, закрывается без денег — как
//! обычная сделка BSC, отменённая до покупки (executor.rs: ledger::finish Closed с причиной, итог 0, без Telegram).
//! «Деньги не двигались» — по журналу шагов settlement_intent: ни одной записи ордера конверсии, целевого ордера,
//! вывода (и их частей — разрешений, закрытых попыток) по id сделки, и ни одной денежной брони cex_funds сделки.
//! Запись шага пишется до любой отправки (settlement_intent::before_send), значит без записи ничего не отправлялось.
//! Кто вызывает: settlement_run.rs (follow — любой отказ прохода), settlement_resume.rs (после перезапуска).
//! От чего зависит: gateway/settlement_intent.rs (вид записей), ledger.rs (finish), ledger.sqlite.
//! Настройки: нет.
use super::{
    deal::{Deal, Step},
    engine::Core,
};
use crate::gateway::settlement_intent::{KIND, LEGACY};
use rusqlite::params;

/// Виды ключей шагов круга: settlement_effect.rs («order»), settlement_target.rs («target-order»),
/// settlement_withdrawal.rs («withdraw»). Ключ — JSON-массив [вид, id сделки, …].
const STEPS: [&str; 3] = ["order", "target-order", "withdraw"];

/// Начала ключей шагов сделки: `["вид","id",`. Принимает: id сделки. Возвращает: начала. Ошибки: JSON.
fn prefixes(deal: &str) -> Result<Vec<String>, String> {
    STEPS
        .iter()
        .map(|step| {
            let full = serde_json::to_string(&(step, deal)).map_err(|e| e.to_string())?;
            let open = full
                .strip_suffix(']')
                .ok_or("Ключ шага без закрывающей скобки")?;
            Ok(format!("{open},"))
        })
        .collect()
}

/// Что делает: проверяет, что по сделке не было ни одного денежного шага. Принимает: ядро, id сделки.
/// Возвращает: true — записей нет (деньги не двигались). Ошибки: SQLite (тогда вызывающий считает, что двигались).
pub(super) async fn untouched(core: &Core, deal: &str) -> Result<bool, String> {
    let p = prefixes(deal)?;
    let id = deal.to_owned();
    core.inner
        .deps
        .db
        .ledger()
        .read(move |c| {
            c.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM core_state WHERE kind IN (?1,?2) AND \
                 (substr(id,1,length(?3))=?3 OR substr(id,1,length(?4))=?4 OR substr(id,1,length(?5))=?5)) \
                 AND NOT EXISTS(SELECT 1 FROM cex_funds WHERE deal=?6)",
                params![KIND, LEGACY, p[0], p[1], p[2], id],
                |r| r.get::<_, bool>(0),
            )
        })
        .await
        .map_err(|e| e.to_string())
}

/// Что делает: закрывает сделку без денег, если деньги не двигались (снимаются бронь quote_cap, место в лимите
/// выводов и замок счёта — они держатся только открытой сделкой). Принимает: ядро, сделку, причину отказа.
/// Возвращает: true — сделка закрыта; false — по сделке есть денежные шаги или журнал не прочитан (сделка остаётся
/// в «Сверке»). Ошибок нет: сбой чтения — в журнал core.settlement_pending.
pub(super) async fn close_if_untouched(core: &Core, deal: &mut Deal, reason: &str) -> bool {
    match untouched(core, &deal.id).await {
        Ok(true) => {
            if let Some(plan) = deal.plan.as_object_mut() {
                plan.remove("settlement_pending");
            }
            let why = format!(
                "пересчёт до покупки: {reason} — ордеров и выводов не было, деньги не двигались"
            );
            super::ledger::finish(core, deal, Step::Closed, &why).await;
            true
        }
        Ok(false) => false,
        Err(e) => {
            let text = format!("{}: журнал денежных шагов не прочитан: {e}", deal.id);
            core.inner
                .deps
                .log(
                    crate::storage::journal::Level::Warn,
                    "core.settlement_pending",
                    None,
                    &text,
                    None,
                )
                .await;
            false
        }
    }
}
