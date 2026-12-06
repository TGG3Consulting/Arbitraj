//! Файл: notify/gas_questions.rs
//! Что делает: решение 497 (M1, spec-T Г, доделка шага 10) — сообщения повторного вопроса «Продать?» (manual.gas_reask)
//! по паре (сделка, nonce): при отправке в любой чат (общий, роли) запоминается (роль, чат, id сообщения) — по кнопке
//! e:gc.<сделка>.<nonce>.y в разметке; когда вопрос закрыт (продажа вошла, очередь разрешилась, ответ принят) — ВСЕ его
//! сообщения правятся на итог и кнопки снимаются (живых кнопок по закрытому вопросу не остаётся). Память — на процесс.
//! Кто вызывает: notify/dispatch.rs (deliver), notify/dispatch_role.rs (to_role) — remember; core/manual_gas.rs (через
//! Notifier::close_gas) — закрытие.
//! От чего зависит: notify/client.rs (клиент роли), roles.rs, tg_methods.rs (edit_text_markup).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;

use super::dispatch::Notifier;
use super::roles::Role;

/// Сообщения вопроса: (роль, чат, id).
type Sent = Vec<(Role, String, i64)>;

static SENT: LazyLock<Mutex<HashMap<(String, u64), Sent>>> = LazyLock::new(Default::default);

/// (сделка, nonce) из разметки вопроса (кнопка e:gc.<сделка>.<nonce>.y). Ошибок нет.
fn key_of(kb: &Option<Value>) -> Option<(String, u64)> {
    let rows = kb.as_ref()?.get("inline_keyboard")?.as_array()?;
    rows.iter()
        .flat_map(|r| r.as_array().into_iter().flatten())
        .find_map(|b| {
            let d = b.get("callback_data")?.as_str()?.strip_prefix("e:gc.")?;
            let mut it = d.rsplitn(3, '.');
            let (_, n, deal) = (it.next()?, it.next()?, it.next()?);
            Some((deal.to_string(), n.parse().ok()?))
        })
}

/// Запомнить отправленное сообщение вопроса. Принимает: код события, разметку, роль, чат, id. Ошибок нет.
pub fn remember(code: &str, kb: &Option<Value>, role: Role, chat: &str, id: i64) {
    if code != "manual.gas_reask" {
        return;
    }
    if let Some(k) = key_of(kb) {
        SENT.lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(k)
            .or_default()
            .push((role, chat.to_string(), id));
    }
}

impl Notifier {
    /// Что делает: вопрос (сделка, nonce) закрыт — все его сообщения правятся на текст итога, кнопки снимаются.
    /// Принимает: сделку, nonce, текст итога. Ошибок нет: сбой правки — в журнал.
    pub async fn close_gas(&self, deal: &str, nonce: u64, text: &str) {
        let list = SENT
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&(deal.to_string(), nonce))
            .unwrap_or_default();
        for (role, chat, id) in list {
            let Ok(ready) =
                super::client::build_role(&self.http, &self.settings, &self.vault, role)
            else {
                continue;
            };
            if let Err(e) = ready.tg.edit_text_markup(&chat, id, text, None).await {
                let line = format!(
                    "Вопрос «Продать?» сделки {deal} (nonce {nonce}): сообщение {id} не исправлено: {e}"
                );
                self.log(crate::storage::journal::Level::Warn, None, line)
                    .await;
            }
        }
    }
}
