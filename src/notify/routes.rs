//! Файл: notify/routes.rs
//! Что делает: маршрутизация исходящих событий по ролям чатов (решение 176) — таблица в одном месте.
//! «Общий» (General) получает все события по-прежнему — по настройкам событий notify.event.* (dispatch.rs), кроме
//! таблицы NOT_GENERAL (решение 251 (г), ниже). Сверх этого событие уходит в чаты ролей из таблицы ROUTES — если роль задана (notify/roles.rs::chat);
//! фильтры notify.event.* к чатам ролей не применяются: задать чат роли и значит включить её.
//! Зеркало «Ручного управления» (manual.record, решение 156) — не по этой таблице: у него своё сообщение с кнопками и
//! напоминания (notify/mirror*.rs), его чат — roles::mirror_role («Неудачные», если задан, иначе «Общий»); оно, как и
//! раньше, уходит по настройкам события manual.record (notify.event.enabled / venues).
//! Выбор по сделке: закрытая сделка — в «Сделки» с любым итогом (решение 191, Тигран 06.11.2026: «итог минусовой
//! сделки точно так же, как и плюсовой, отправляется именно в чат удачных сделок»; было — минусовая в «Неудачные»).
//! Остановленная или переданная человеку сделка в «Сделки» не идёт — её запись с кнопками уходит в «Неудачные»
//! зеркалом «Ручного управления».
//! Решение 230: пауза от сверки балансов (risk.reconcile_paused) — ещё и в «Неудачные».
//! Решение 251, ответ (г) Тиграна 10.11: событие из таблицы NOT_GENERAL в «Общий» не идёт, если задан чат его роли
//! (deal.closed — итог есть в «Сделки»; stuck.loss_alert — та же запись с кнопками в «Неудачные», manual.record); чат
//! роли не задан — «Общий», как раньше (чтобы не потерять).
//! Кто вызывает: notify/dispatch_role.rs (send_tagged), notify/dispatch.rs (deliver — not_general).
//! От чего зависит: notify/roles.rs, settings.
//! Решение 253, дополнение t85 (Тигран 11.11): venue.account_problem и venue.withdraw_limit — в чат «Аккаунты»
//! (notify.accounts_chat) вместо «Общего»; чат не задан — в «Общий», как раньше. Отправка — core/deps.rs notify_tagged.
//! Настройки: нет своих (чаты ролей — notify/roles.rs: notify.deals_chat, notify.failures_chat, notify.accounts_chat).

use crate::settings::store::Store;

use super::roles::{self, Role};

/// Признак события для маршрута (у закрытия сделки — знак итога).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// Без признака.
    Plain,
    /// Сделка закрыта с итогом ≥ 0 (core/deal_text.rs::outcome).
    Profit,
    /// Сделка закрыта с итогом < 0.
    Loss,
}

/// Таблица маршрутов: (код события из notify/catalog.rs, признак, роли сверх «Общего»).
#[rustfmt::skip]
pub static ROUTES: &[(&str, Tag, &[Role])] = &[
    ("deal.closed", Tag::Profit, &[Role::Deals]),
    // Решение 191 (Тигран, 06.11.2026): итог минусовой сделки — как и плюсовой, в чат «Сделки», не в «Неудачные».
    ("deal.closed", Tag::Loss, &[Role::Deals]),
    // Решение 230 (Тигран, 08.11.2026): сверка поставила паузу площадке или кошельку DEX — короткое сообщение в чат
    // проблем «Неудачные».
    ("risk.reconcile_paused", Tag::Plain, &[Role::Failures]),
    // Решение 253, дополнение t85 (Тигран 11.11): «проблема в аккаунте» и «лимит вывода исчерпан» — в чат «Аккаунты».
    ("venue.account_problem", Tag::Plain, &[Role::Accounts]),
    ("venue.withdraw_limit", Tag::Plain, &[Role::Accounts]),
    // Решение 497 (spec-T Б): нехватка газа на отмену и её пополнение — в «Неудачные».
    ("gas.buy_needed", Tag::Plain, &[Role::Failures]),
    ("gas.funded", Tag::Plain, &[Role::Failures]),
    ("manual.gas_reask", Tag::Plain, &[Role::Failures]),
];

/// Решение 497 (spec-T Д, Р13.8): новые алерты «Неудачных» этого релиза — копия дежурному (notify/duty.rs relay; тот же
/// текст без кнопок). Правило: событие, добавленное в ROUTES с Role::Failures, в том же коммите вносится сюда.
/// risk.reconcile_paused и stuck.loss_alert — нет (существующие, дежурному не добавляются).
pub static DUTY_COPY: &[&str] = &["gas.buy_needed", "gas.funded", "manual.gas_reask"];

/// Решение 251 (г): (код события, роль) — событие НЕ идёт в «Общий», если чат роли задан (roles::chat).
#[rustfmt::skip]
pub static NOT_GENERAL: &[(&str, Role)] = &[
    // Итог сделки — в «Сделки» (ROUTES); в «Общем» был дублем.
    ("deal.closed", Role::Deals),
    // Алерт без кнопок; та же запись с кнопками — в «Неудачные» дублем «Ручного управления» (manual.record).
    ("stuck.loss_alert", Role::Failures),
    // Дополнение t85: алерты аккаунта — в «Аккаунты» вместо «Общего», если чат задан (как 251 (г)).
    ("venue.account_problem", Role::Accounts),
    ("venue.withdraw_limit", Role::Accounts),
    // Решение 497 (spec-T Б): газ — в «Неудачные» вместо «Общего», если чат задан.
    ("gas.buy_needed", Role::Failures),
    ("gas.funded", Role::Failures),
    ("manual.gas_reask", Role::Failures),
];

/// Не слать ли событие в «Общий»: оно в NOT_GENERAL и чат его роли задан. Принимает: настройки, код.
/// Возвращает: роль, куда событие идёт вместо «Общего», или None — в «Общий», как раньше. Ошибок нет.
pub fn not_general(settings: &Store, code: &str) -> Option<Role> {
    NOT_GENERAL
        .iter()
        .find(|(c, r)| *c == code && roles::chat(settings, *r).is_some())
        .map(|(_, r)| *r)
}

/// Роли сверх «Общего» для события. Принимает: код, признак. Возвращает: роли (пусто — только «Общий»). Ошибок нет.
pub fn extra(code: &str, tag: Tag) -> &'static [Role] {
    ROUTES
        .iter()
        .find(|(c, t, _)| *c == code && *t == tag)
        .map(|(_, _, r)| *r)
        .unwrap_or(&[])
}

#[cfg(test)]
mod duty_copy_guard {
    use super::*;

    /// Решение 497 (spec-T Д): каждый код DUTY_COPY есть в ROUTES с ролью «Неудачные»; существующие алерты «Неудачных»
    /// (risk.reconcile_paused, stuck.loss_alert) дежурному не добавляются.
    #[test]
    fn duty_copy_is_failures_route() {
        for c in DUTY_COPY {
            assert!(
                ROUTES
                    .iter()
                    .any(|(code, _, roles)| code == c && roles.contains(&Role::Failures)),
                "{c}"
            );
        }
        assert!(!DUTY_COPY.contains(&"risk.reconcile_paused"));
        assert!(!DUTY_COPY.contains(&"stuck.loss_alert"));
    }
}
