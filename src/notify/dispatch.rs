//! Файл: notify/dispatch.rs
//! Что делает: решает, отправлять ли событие в Telegram, и отправляет.
//! Событие уходит, только если в интерфейсе включено (notify.event.enabled = да)
//! и площадка события есть в списке notify.event.venues (пустой список или не задан — все площадки).
//! Результат отправки (или причина, почему не ушло) пишется в журнал.
//! Кто вызывает: любые компоненты через Notifier::send (и send_with_buttons — для событий с кнопками,
//! например stuck.loss_alert; send_tagged — событие ещё и в чаты ролей, dispatch_role.rs); notify/settings_watch.rs.
//! Это чат «Общий» (решение 176, notify/roles.rs): его поведение не меняется.
//! Решение 251: текст — по единому шаблону (notify/alert.rs) в HTML (notify/tg_html.rs); исходный текст события —
//! в журнал (data.text записи «Отправлено в Telegram»).
//! Решение 251 (г, Тигран 10.11): deal.closed и stuck.loss_alert не идут в «Общий», если задан чат их роли
//! (notify/routes.rs NOT_GENERAL); события связи площадки склеиваются по площадке (notify/glue.rs).
//! Решение 251, дополнение (Тигран 10.11): выключенное событие (notify.event.enabled = нет) — одной записью в журнал,
//! если у места события своей записи нет (notify/journal_off.rs).
//! Решение 340 (Тигран 16.11): send / send_with_buttons / send_tagged / later не ждут Telegram — задание уходит в
//! очередь (notify/queue.rs, порядок постановки сохраняется), вызывающий сразу идёт дальше; отправка, журнал итога и
//! повторы — как раньше, в фоновой задаче очереди. Карточка сделки — на момент постановки.
//! Решение 408 (t193): кнопки самого события (тревоги) — из задания Notifier::send_acts (notify/acts.rs).
//! От чего зависит: notify/client.rs, notify/catalog.rs, notify/callback.rs, notify/alert.rs, notify/tg_html.rs,
//! notify/routes.rs, notify/glue.rs, notify/journal_off.rs, notify/queue.rs, notify/alert_card.rs (Snap),
//! settings, secrets, storage/journal.
//! Настройки: notify.event.enabled / venues / condition (область «событие»), notify.telegram_*, notify.queue_max,
//! notify.chat_min_interval_ms, notify.retry_max (через queue.rs).
//!
//! notify.event.condition пока не проверяется: формат условия утверждается на этапе 5.
//! Если условие задано, событие НЕ отправляется, а в журнал пишется причина — чтобы не слать
//! того, что Тигран хотел отфильтровать.

use serde_json::json;

use crate::secrets::Vault;
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::{Journal, Level};

use super::{callback, catalog, client};

/// Минимальный интервал отправок в один чат, мс (решение 497, spec-T А.2).
pub const CHAT_MIN_INTERVAL: &str = "notify.chat_min_interval_ms";

/// Текст сообщения события (без разметки). Решение 164: первая строка — значок и что случилось (notify/heads.rs);
/// текст со своим заголовком (собран notify/human.rs Msg) уходит как есть; текст ядра «<id сделки>: …» — по шаблону
/// решения 251 (Msg): «Сделка: <id>» под заголовком, строки текста — фактами (длинный hex и JSON сокращены, ссылки на
/// номера решений убраны). Принимает: код, событие каталога, текст. Возвращает: текст. Ошибок нет.
pub fn body(code: &str, def: &catalog::EventDef, text: &str) -> String {
    if super::human::has_head(text) {
        return text.to_string();
    }
    let (id, rest) = super::human::split_deal(text);
    let mut m = super::human::Msg::titled(code, def.title);
    for l in super::reason::tidy(rest).lines() {
        m = m.line(l);
    }
    m.id(id.unwrap_or_default()).render()
}

/// Текст события для Telegram: HTML по шаблону решения 251 (notify/alert.rs::telegram). Ошибок нет.
pub fn html(code: &str, def: &catalog::EventDef, text: &str) -> String {
    super::alert::telegram(&body(code, def, text))
}

/// Отправитель уведомлений. Дешёво клонируется.
#[derive(Clone)]
pub struct Notifier {
    pub http: reqwest::Client,
    pub settings: Store,
    pub vault: Vault,
    pub journal: Journal,
}

impl Notifier {
    /// Отправляет событие, если оно включено.
    /// Принимает: код события из notify/catalog.rs, площадку (если есть), текст.
    /// Ошибок не возвращает: всё, что пошло не так, пишется в журнал.
    /// Решение 251 (г): события связи площадки (notify/glue.rs GLUED) склеиваются — одно сообщение на площадку за пачку.
    /// Решение 340: не ждёт Telegram — задание в очередь (notify/queue.rs), возврат сразу.
    pub async fn send(&self, code: &str, venue: Option<&str>, text: &str) {
        if super::glue::glued(code) {
            return super::glue::push(self, code, venue, text);
        }
        self.queued(code, venue, text, None);
    }

    /// Как send, но ответ 429 — одна повторная попытка ровно через parameters.retry_after (ResponseParameters,
    /// https://core.telegram.org/bots/api#responseparameters). Решение 251: склейка изменений настроек
    /// (notify/settings_watch.rs) — 09.11 19:12 пачка изменений получила 429. Ошибок нет: всё — в журнал.
    /// Решение 497 (spec-T А.2): обёртка над общей очередью — повтор при 429 делает deliver.
    pub async fn send_retry(&self, code: &str, venue: Option<&str>, text: &str) {
        self.queued(code, venue, text, None);
    }

    /// Отправляет событие с кнопками из каталога (решение 37), если оно включено.
    /// Принимает: код события, площадку, текст, id объекта, к которому относятся кнопки (например id алерта
    /// StuckAlert) — он уходит в callback_data. Если кнопки собрать нельзя (id длиннее предела протокола),
    /// сообщение всё равно уходит — без кнопок, с причиной в тексте и в журнале.
    /// Ошибок не возвращает: всё, что пошло не так, пишется в журнал.
    pub async fn send_with_buttons(
        &self,
        code: &str,
        venue: Option<&str>,
        text: &str,
        object_id: &str,
    ) {
        // Решение 340: не ждёт Telegram — очередь (notify/queue.rs).
        self.queued(code, venue, text, Some(object_id));
    }

    /// Общая часть send и send_with_buttons: фильтры события, сборка клиента, отправка, журнал.
    /// Возвращает: Some(секунды) — Telegram ответил 429 с retry_after (повторить можно через столько), иначе None.
    pub(super) async fn deliver(
        &self,
        code: &str,
        venue: Option<&str>,
        text: &str,
        object: Option<&str>,
    ) -> Option<u64> {
        let Some(def) = catalog::find(code) else {
            self.log(
                Level::Error,
                venue,
                format!("Неизвестное событие уведомлений: {code}"),
            )
            .await;
            return None;
        };
        // Решение 251, дополнение (Тигран 10.11): выключенное событие — одной записью в журнал (notify/journal_off.rs).
        if super::journal_off::off(&self.settings, code) {
            self.journal_off(code, def, venue, text).await;
            return None;
        }
        if !self.passes(code, venue) {
            return None;
        }
        // Решение 251 (г): событие идёт в чат своей роли вместо «Общего», если он задан (routes.rs NOT_GENERAL).
        if super::routes::not_general(&self.settings, code).is_some() {
            return None;
        }
        if self
            .settings
            .event_value("notify.event.condition", code)
            .is_some()
        {
            self.log(
                Level::Warn,
                venue,
                format!(
                    "«{}» не отправлено: условия событий проверяются с этапа 5",
                    def.title
                ),
            )
            .await;
            return None;
        }
        let ready = match client::build(&self.http, &self.settings, &self.vault) {
            Ok(r) => r,
            Err(e) => {
                self.log(
                    Level::Warn,
                    venue,
                    format!("«{}» не отправлено: {}", def.title, e.message),
                )
                .await;
                return None;
            }
        };
        let mut plain = body(code, def, text);
        let kb = match object.map(|id| callback::keyboard(def, id)) {
            // Решение 408: кнопки самого события (notify/acts.rs, задание Notifier::send_acts).
            None => {
                let (kb, notes) = super::acts::keyboard(&super::acts::current());
                if !notes.is_empty() {
                    plain.push_str(&format!("\n\n{}", notes.join("\n")));
                }
                kb
            }
            Some(Ok(None)) => None,
            Some(Ok(Some(kb))) => Some(kb),
            Some(Err(e)) => {
                let why = format!("кнопки не добавлены: {e}");
                self.log(Level::Error, venue, format!("«{}»: {why}", def.title))
                    .await;
                plain.push_str(&format!("\n\n({why})"));
                None
            }
        };
        // Решение 251: шаблон алерта в HTML (notify/alert.rs); полный исходный текст — в журнал (data.text), туда
        // же ведёт строка «Подробно (полностью — в журнале)».
        // Решение 497 (spec-T А.2): 429 — пауза чата retry_after (chat_pace.rs) и повтор того же сообщения, пока
        // queue::retry_allowed; темп чата — notify.chat_min_interval_ms.
        let html = super::alert::telegram(&plain);
        let gap = self.settings.integer(CHAT_MIN_INTERVAL, At::default()).ok();
        let mut tries = 0;
        let sent = loop {
            super::chat_pace::wait(&ready.chat, gap).await;
            let r = ready.tg.send_html(&ready.chat, &html, kb.clone()).await;
            match r.as_ref().err().and_then(super::tg_methods::retry_after) {
                Some(s) => {
                    super::chat_pace::pause(&ready.chat, s);
                    tries += 1;
                    if !super::queue::retry_allowed(self, tries) {
                        super::queue::retry_lost(self, code, venue, tries);
                        break r;
                    }
                }
                None => break r,
            }
        };
        match sent {
            Ok(id) => {
                // Решение 497 (M1): сообщение вопроса «Продать?» — запомнить для правки при закрытии.
                super::gas_questions::remember(
                    code,
                    &kb,
                    super::roles::Role::General,
                    &ready.chat,
                    id,
                );
                let _ = self
                    .journal
                    .write(
                        Level::Info,
                        "notify",
                        venue,
                        format!("Отправлено в Telegram: {}", def.title),
                        Some(json!({ "code": code, "text": text })),
                    )
                    .await;
                None
            }
            Err(e) => {
                self.log(
                    Level::Error,
                    venue,
                    format!("«{}» не отправлено: {e}", def.title),
                )
                .await;
                None
            }
        }
    }

    /// Включено ли событие (notify.event.enabled = да) и разрешена ли площадка (notify.event.venues).
    /// Принимает: код события, площадку. Возвращает: true — проходит. Ошибок нет.
    fn passes(&self, code: &str, venue: Option<&str>) -> bool {
        let enabled = self
            .settings
            .event_value("notify.event.enabled", code)
            .and_then(|v| v.as_bool());
        if enabled != Some(true) {
            return false;
        }
        if let (Some(v), Some(list)) = (
            venue,
            self.settings.event_value("notify.event.venues", code),
        ) {
            let allowed: Vec<&str> = list
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                .unwrap_or_default();
            if !allowed.is_empty() && !allowed.contains(&v) {
                return false;
            }
        }
        true
    }

    /// Уйдёт ли событие (как в deliver: включено, площадка, условие не задано) — для дубля «Ручного управления»
    /// (notify/mirror.rs, событие manual.record), который шлёт сам. Принимает: код, площадку. Ошибок нет.
    pub fn allows(&self, code: &str, venue: Option<&str>) -> bool {
        self.passes(code, venue)
            && self
                .settings
                .event_value("notify.event.condition", code)
                .is_none()
    }

    /// Запись в журнал от имени уведомлений. Ошибка журнала уже выведена в лог процесса.
    pub(super) async fn log(&self, level: Level, venue: Option<&str>, message: String) {
        let _ = self
            .journal
            .write(level, "notify", venue, message, Some(json!({})))
            .await;
    }
}
