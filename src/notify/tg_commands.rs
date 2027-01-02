//! Файл: notify/tg_commands.rs
//! Что делает: сообщения в Telegram (решение 157) по роли чата (решение 176, notify/roles.rs) и только от разрешённых
//! пользователей роли. «Общий» — как раньше: команды /help, /menu и /dev (меню управления), /status, /manual, /start,
//! /resume, /pause, /stop (короткие пути плашки режима — с подтверждением «Да, …»); в группе «/cmd@другой_бот» — не нам,
//! игнор. «Общий» и «Неудачные» — ответ человека на вопрос суммы «Продано вручную» (ForceReply, решение 156) — дальше
//! подтверждение «Да, …» с этой суммой. «Управление» — /menu (и /start, /help) — главное меню кнопками; ответ на
//! вопрос суммы перевода USDT (notify/ctl/transfer_press.rs). «Сделки» — сообщения не принимаются.
//! Список команд регистрируется setMyCommands (подсказка по «/», https://core.telegram.org/bots/api#setmycommands).
//! Кто вызывает: notify/updates.rs — на каждое Update с message.
//! От чего зависит: press.rs (Ctx, chat_matches), press_confirm.rs, press_record.rs, menu_press.rs, mirror_state.rs.
//! Настройки: нет.

use crate::core::risk::Mode;
use crate::storage::journal::Level;

use super::menu_press::control_action;
use super::mirror_state::{Pending, lock};
use super::press::{Ctx, chat_matches};
use super::press_record::ALREADY;
use super::prompt::{Prompt, STALE};
use super::roles::{self, Role};
use super::tg_buttons::InMessage;

/// Команды бота: (команда без «/», описание) — для /help и setMyCommands.
pub const COMMANDS: &[(&str, &str)] = &[
    ("help", "Список команд"),
    (
        "menu",
        "Меню управления: состояние, ручное управление, режим, площадки, лимит дня",
    ),
    ("dev", "То же, что /menu"),
    (
        "status",
        "Состояние системы — как плашка режима в интерфейсе",
    ),
    (
        "manual",
        "Ручное управление: записи, ждущие действия, с их кнопками",
    ),
    ("start", "Старт — система в работу (с подтверждением)"),
    (
        "resume",
        "То же, что /start: снять паузу или стоп (с подтверждением)",
    ),
    (
        "pause",
        "Пауза — новые сделки не открываются, идущие доводятся (с подтверждением)",
    ),
    (
        "stop",
        "Стоп — новые сделки не открываются (с подтверждением)",
    ),
];

/// Команды чата «Управление» (решение 176: всё кнопками, команда — только открыть меню).
pub const CONTROL_COMMANDS: &[(&str, &str)] =
    &[("menu", "Главное меню: состояние, балансы, перевод USDT")];

/// Разбирает команду. Принимает: текст, имя бота. Возвращает: команду строчными без «/» или None — не команда или
/// адресована другому боту («/cmd@другой»).
pub fn parse(text: &str, bot: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.strip_prefix('/')?;
    let (cmd, to) = word
        .split_once('@')
        .map_or((word, None), |(c, b)| (c, Some(b)));
    if to.is_some_and(|b| !b.eq_ignore_ascii_case(bot)) || cmd.is_empty() {
        return None;
    }
    Some(cmd.to_lowercase())
}

/// Текст /help.
pub fn help() -> String {
    let mut t = String::from("Команды бота ARB (изменение настроек — только в интерфейсе):");
    for (c, d) in COMMANDS {
        t.push_str(&format!("\n/{c} — {d}"));
    }
    t
}

impl Ctx<'_> {
    /// Обрабатывает сообщение. Ошибок не возвращает: всё — в журнал и ответом в чат.
    pub async fn message(&self, m: InMessage) {
        let who = m
            .from
            .as_ref()
            .map(|u| u.describe())
            .unwrap_or_else(|| "без автора".into());
        if !chat_matches(self.chat, &m.chat) {
            return self
                .log(
                    Level::Warn,
                    format!("Сообщение из чужого чата {} от {who} — игнор", m.chat.id),
                )
                .await;
        }
        let allowed = m
            .from
            .as_ref()
            .is_some_and(|u| roles::allowed(self.settings, self.role, u));
        if !allowed {
            return self
                .log(
                    Level::Warn,
                    format!(
                        "Чат «{}»: сообщение от неразрешённого {who} — игнор",
                        self.role.title()
                    ),
                )
                .await;
        }
        let text = m.text.clone().unwrap_or_default();
        let to = m.reply_to_message.as_ref();
        let prompt = to.and_then(|r| lock(self.state).prompts.remove(&(m.chat.id, r.message_id)));
        if let Some(p) = prompt.as_ref().filter(|p| p.code == super::press_gas::PROMPT) {
            // Решение 497 (spec-T Б): ответ суммой на «Купить газ» (press_gas.rs).
            return self.gas_amount(&p.key, &text, m.message_id, &who).await;
        }
        if let Some(p) = prompt {
            return self.amount(&p, &text, (m.chat.id, m.message_id), &who).await;
        }
        if self.stale(&m, &text) {
            return self.say(STALE, Some(m.message_id)).await;
        }
        // Решение 192: в «Управлении» вопрос суммы записи (карточка проблемной сделки) — выше; остальное — его диалоги.
        if self.role == Role::Control {
            return self.ctl_message(&m, &text, &who).await;
        }
        // «Неудачные» — только ответы на вопрос суммы; команды меню — у «Общего» (как раньше) и «Управления».
        if self.role != Role::General {
            return;
        }
        let Some(cmd) = parse(&text, self.bot) else {
            return;
        };
        self.log(Level::Info, format!("Telegram: {who} — команда /{cmd}"))
            .await;
        let mode = match cmd.as_str() {
            "help" => return self.say(&help(), Some(m.message_id)).await,
            "menu" | "dev" => return self.send_screen("root").await,
            "status" => return self.send_screen("st").await,
            "manual" => return self.send_screen("man").await,
            "start" | "resume" => Mode::Running,
            "pause" => Mode::Paused,
            "stop" => Mode::Stopped,
            _ => {
                return self
                    .say(
                        &format!("Неизвестная команда /{cmd}. Список — /help"),
                        Some(m.message_id),
                    )
                    .await;
            }
        };
        match control_action(&self.core.control(), &format!("mode.{mode:?}")) {
            Ok(p) => self.ask("", Some(m.message_id), p).await,
            Err(why) => {
                self.say(&format!("Недоступно: {why}"), Some(m.message_id))
                    .await
            }
        }
    }

    /// Ответ на вопрос суммы: подтверждение «Да, …» с этой суммой (число проверит ядро, как у экрана).
    /// Площадка сменилась — вопрос заново (prompt.rs). Принимает: вопрос, текст ответа, (чат, сообщение), кто. Ошибок нет.
    async fn amount(&self, p: &Prompt, text: &str, (chat, reply_to): (i64, i64), who: &str) {
        let key = p.key.as_str();
        let Some(r) = self.live_record(key) else {
            return self.say(ALREADY, Some(reply_to)).await;
        };
        // Решение 770: запись жива, а кнопки с этим кодом нет: валюты в вопросе теперь другие.
        let Some(b) = r.button(&p.code).cloned() else {
            return self.say(super::prompt::CHANGED, Some(reply_to)).await;
        };
        self.log(
            Level::Info,
            format!(
                "Telegram: {who} ввёл сумму «{}» для «{}» ({key})",
                text.trim(),
                b.title
            ),
        )
        .await;
        if self.moved(p, &b, (chat, reply_to)).await {
            return;
        }
        let p = Pending {
            key: Some(key.into()),
            action: b.action_with(Some(text)),
            title: b.title.clone(),
            question: b.confirm_with(Some(text)),
        };
        self.ask("", Some(reply_to), p).await;
    }

    /// Простое сообщение в чат (ответом на сообщение). Ошибка — в журнал.
    pub async fn say(&self, text: &str, reply_to: Option<i64>) {
        if let Err(e) = self.tg.send_markup(self.chat, text, None, reply_to).await {
            self.log(Level::Error, format!("Ответ в Telegram не отправлен: {e}"))
                .await;
        }
    }
}
