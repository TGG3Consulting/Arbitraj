//! Файл: notify/press_gas_cap.rs
//! Что делает: решение 497 (M1, spec-T Г; Р13.12, Р16.1, Р18.1) — ответ на повторный вопрос «Продать?» (событие
//! manual.gas_reask, кнопки e:gc.<сделка>.<nonce>.<y|n>): сразу команда ядра GasConfirm / GasConfirmNo{deal,
//! Some(nonce)} (вопрос и есть подтверждение) — без срока notify.dialog_ttl_s (кода gc нет в MONEY): защиту даёт
//! ядро — исполняется, только пока трекер держит nonce («уже разрешилось» иначе). Сообщение вопроса правится на итог,
//! кнопки снимаются. Первый вопрос (итог команды продажи) — press_confirm.rs (Pending GasConfirm{deal, None}).
//! Кто вызывает: notify/press_event.rs (event_button, «gc»).
//! От чего зависит: press_run.rs (run_pending_full), press_event.rs (pending), core (GasConfirm).
//! Настройки: нет.

use crate::core::types::ManualAction;

use super::press::Ctx;
use super::press_event::{BAD, pending};
use super::press_run::run_pending_full;
use super::tg_buttons::{CallbackQuery, CbMessage};

impl Ctx<'_> {
    /// «Да» / «Нет» повторного вопроса. Принимает: нажатие, сообщение, «<сделка>.<nonce>.<y|n>». Ошибок нет.
    pub async fn gas_cap_answer(&self, q: &CallbackQuery, msg: &CbMessage, arg: &str) {
        let mut it = arg.rsplitn(3, '.');
        let (Some(yn), Some(n), Some(deal)) = (it.next(), it.next(), it.next()) else {
            return self.answer(&q.id, Some(BAD)).await;
        };
        let Ok(nonce) = n.parse::<u64>() else {
            return self.answer(&q.id, Some(BAD)).await;
        };
        let (deal, nonce) = (deal.to_string(), Some(nonce));
        let action = if yn == "y" {
            ManualAction::GasConfirm { deal, nonce }
        } else {
            ManualAction::GasConfirmNo { deal, nonce }
        };
        self.answer(&q.id, Some("Выполняю…")).await;
        let p = pending(action, None, String::new());
        let (text, _) = run_pending_full(
            self.core,
            self.journal,
            self.state,
            &p,
            &q.from,
            msg.chat.id,
        )
        .await;
        let base = msg.text.clone().unwrap_or_default();
        let chat = msg.chat.id.to_string();
        let _ = self
            .tg
            .edit_text_markup(&chat, msg.message_id, &format!("{base}\n\n{text}"), None)
            .await;
    }
}
