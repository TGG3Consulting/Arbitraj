//! Файл: core/cash_return_state/silence.rs
//! Что делает: решение 624 — возвраты USDT, поднятые после перезапуска, не выяснены за срок (late.rs term): одна тревога
//! exec.transfer_slow на все сделки. Срок идёт не от запуска, а от первого ответа площадки, как и срок поиска (rounds.rs):
//! до него возвратов ещё никто не проверял. Вечного молчания нет:
//! - секреты заперты дольше того же срока от запуска — одно сообщение «введите пароль, N возвратов ждут проверки»;
//! - пароль введён, а площадка не отвечает — та же тревога через срок от последнего круга с запертыми секретами.
//!
//! Токен Telegram лежит в тех же секретах: пока они заперты, сообщение видно в журнале на экране, в Telegram оно не уйдёт.
//! Кто вызывает: restart.rs (new, tell), rounds.rs (round, saw). От чего зависит: late.rs, search.rs (Lost, Wait), secrets (через
//! notify), notify. Настройки: как у late.rs.

use std::time::{Duration, Instant};

use crate::core::cash_return_state::late;
use crate::core::engine::Core;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::super::search::{Lost, Wait};

/// Возвраты с одним сроком.
struct Group {
    max: Duration,
    /// ID перевода и сделка.
    rows: Vec<(String, String)>,
    /// Первый ответ площадки хотя бы об одном из них.
    heard: Option<Instant>,
    told: bool,
}

/// За чем следим от запуска.
pub struct Watch {
    start: Instant,
    groups: Vec<Group>,
    /// Последний круг, когда секреты были заперты (не были — запуск).
    free: Instant,
    /// Заперты ли в этом круге; просили ли уже пароль.
    shut: bool,
    asked: bool,
}

impl Watch {
    /// Принимает: ядро, выводы на проверку. Срок не задан — за выводом не следим. Ошибок нет.
    pub fn new(core: &Core, list: &[Lost]) -> Self {
        let start = Instant::now();
        let mut groups: Vec<Group> = vec![];
        for x in list {
            let Some(max) = late::term(core, &x.from, &x.to, x.clue.coins.as_ref().map(|c| &c.0)) else { continue };
            late::watch(core, &x.relay, &x.deal, start);
            let (max, row) = (Duration::from_secs(max), (x.relay.clone(), x.deal.clone()));
            match groups.iter_mut().find(|g| g.max == max) {
                Some(g) => g.rows.push(row),
                None => groups.push(Group { max, rows: vec![row], heard: None, told: false }),
            }
        }
        Self { start, groups, free: start, shut: false, asked: false }
    }

    /// Начало круга вопросов. Ошибок нет.
    pub fn round(&mut self, core: &Core) {
        let secrets = core.inner.deps.notifier.vault.status();
        self.shut = false;
        if secrets.file_exists && !secrets.unlocked {
            self.lock();
        }
    }

    fn lock(&mut self) {
        (self.shut, self.free) = (true, Instant::now());
    }

    /// Вопрос о выводе остался без итога: ответила ли площадка. Ошибок нет.
    pub fn saw(&mut self, relay: &str, w: &Wait) {
        if w.locked {
            self.lock();
        }
        if w.counts && let Some(g) = self.groups.iter_mut().find(|g| g.rows.iter().any(|r| r.0 == relay)) {
            g.heard.get_or_insert_with(Instant::now);
        }
    }

    /// Конец круга, выясненное уже в учёте: сообщает, если срок вышел (см. шапку). Ошибок нет.
    pub async fn tell(&mut self, core: &Core) {
        let deps = &core.inner.deps;
        for g in self.groups.iter_mut().filter(|g| !g.told) {
            if g.heard.unwrap_or(self.free).elapsed() < g.max {
                continue;
            }
            g.told = true;
            let deals = late::overdue(core, &g.rows, self.start);
            if deals.is_empty() {
                continue;
            }
            let max = g.max.as_secs();
            let text = format!("Возвраты USDT не выяснены за {max} с после перезапуска: {}", deals.join(", "));
            deps.log(Level::Warn, "core.usdt_return", None, text, None).await;
            let head = format!("Возвраты USDT идут дольше срока — {}", deals.len());
            let tg = deals.iter().fold(h::Msg::new(h::WARN, head), |m, d| m.line(d));
            let tg = tg.line("Бот проверяет, дошли ли они, вторых переводов не шлёт").render();
            deps.notify("exec.transfer_slow", None, &tg).await;
        }
        let waits = |g: &Group| g.heard.is_none() && self.start.elapsed() >= g.max && late::open(core, &g.rows) > 0;
        if !self.shut || self.asked || !self.groups.iter().any(waits) {
            return;
        }
        self.asked = true;
        let n: usize = self.groups.iter().map(|g| late::open(core, &g.rows)).sum();
        let text = format!("Введите пароль секретов: возвратов USDT ждут проверки — {n}");
        deps.log(Level::Warn, "core.usdt_return", None, &text, None).await;
        let tg = h::Msg::new(h::WARN, text).line("Без пароля бот не узнает, дошли ли они; вторых переводов не шлёт");
        deps.notify("exec.transfer_slow", None, &tg.render()).await;
    }
}
