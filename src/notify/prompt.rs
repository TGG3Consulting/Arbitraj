//! Файл: notify/prompt.rs
//! Что делает: вопрос суммы кнопки записи («Продано вручную») сообщением с ForceReply и память о нём: запись, код кнопки и
//! площадка, которую вопрос назвал. Решение 621: к ответу площадка сменилась (бот увидел отказ вывода) — сумма не идёт дальше,
//! вопрос задаётся заново с новой площадкой. Вопросы — только в памяти: ответ на забытый получает «вопрос устарел».
//! Кто вызывает: press_record.rs (ask_sum), tg_commands.rs (ответ), mirror_state.rs (память). От чего зависит: tg_methods.rs,
//! core/types. Настроек нет.
//!
//! ForceReply: https://core.telegram.org/bots/api#forcereply

use crate::core::types::{ManualAction, ManualButton, VenueId};
use crate::storage::journal::Level;

use super::human as hu;
use super::mirror_state::lock;
use super::press::Ctx;
use super::tg_buttons::InMessage;
use super::tg_methods::force_reply;

/// Чем кончается каждый вопрос суммы.
pub const ASK: &str = "Ответьте на это сообщение числом.";

/// Ответ суммой на вопрос, которого бот не помнит: после перезапуска или уже отвеченный.
pub const STALE: &str = "Вопрос устарел, сумма не записана — нажмите кнопку ещё раз";

/// Ответ суммой, когда такой кнопки у записи больше нет: она теперь спрашивает о другом.
pub const CHANGED: &str = "Вопрос изменился, сумма не записана — нажмите кнопку записи ещё раз";

/// Вопрос суммы (ForceReply): на какое сообщение ждём ответ — запись, код кнопки и площадка вопроса.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub key: String,
    pub code: String,
    pub at: Option<VenueId>,
}

/// Площадка, о которой спрашивает кнопка. None — не «Продано вручную». Ошибок нет.
fn place(b: &ManualButton) -> Option<&VenueId> {
    match &b.action {
        ManualAction::SoldManually { at, .. } => at.as_ref(),
        _ => None,
    }
}

impl Ctx<'_> {
    /// Задаёт вопрос суммы. Принимает: (чат, сообщение, на которое отвечаем), ключ записи, кнопку, строку перед вопросом.
    /// Возвращает: задан ли; сбой — в журнале.
    pub async fn ask_sum(&self, (chat, reply_to): (i64, i64), key: &str, b: &ManualButton, before: &str) -> bool {
        // Аудит USDT/USDC (29.11.2026): монету называет сам вопрос (монета площадки, где лежали монеты: USDC у base_dex),
        // приписка и подсказка поля — без «USDT».
        let text = format!("{before}{}\n{ASK}", b.input.as_deref().unwrap_or_default());
        match self.tg.send_markup(self.chat, &text, Some(force_reply("число")), Some(reply_to)).await {
            Ok(id) => {
                let p = Prompt { key: key.into(), code: b.code.clone(), at: place(b).cloned() };
                lock(self.state).prompts.insert((chat, id), p);
                true
            }
            Err(e) => {
                self.log(Level::Error, format!("«{}»: вопрос суммы не отправлен: {e}", b.title)).await;
                false
            }
        }
    }

    /// Ответ суммой на забытый вопрос бота. Команды, обычные сообщения и живой вопрос «Управления» — нет. Ошибок нет.
    pub fn stale(&self, m: &InMessage, text: &str) -> bool {
        let Some(r) = &m.reply_to_message else { return false };
        let asked = r.text.as_deref().is_some_and(|t| t.trim_end().ends_with(ASK));
        let sum = text.trim_start().starts_with(|c: char| c.is_ascii_digit());
        asked && sum && !super::ctl::sessions::lock(self.ctl).prompts.contains_key(&(m.chat.id, r.message_id))
    }

    /// Ответ на вопрос о прежней площадке: вопрос заново, сумма не идёт дальше. Принимает: прежний вопрос, кнопку сейчас, (чат,
    /// сообщение ответа). Возвращает: да — площадка сменилась. Ошибок нет: сбой — в журнале.
    pub async fn moved(&self, p: &Prompt, b: &ManualButton, at: (i64, i64)) -> bool {
        let (Some(old), Some(new)) = (&p.at, place(b)) else { return false };
        if old == new {
            return false;
        }
        let before = format!("Площадка сменилась: вопрос был о {}, теперь {}. Сумма не записана.\n\n", hu::venue(&old.0), hu::venue(&new.0));
        self.ask_sum(at, &p.key, b, &before).await;
        true
    }
}
