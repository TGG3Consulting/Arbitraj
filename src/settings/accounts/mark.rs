//! Файл: settings/accounts/mark.rs
//! Что делает: решение 668 — отметка «кошельки и маппинг не менялись»: снимок состояния (mod.rs snap). Любая запись — кошелёк,
//! исполнитель и его версия, заёмщик и его сверка, строка маппинга, список — ставит новый снимок (publish), и отметки
//! не равны. Номер Accounts::changed не годится: сверка версии исполнителя и заёмщика его не поднимает (edit_version.rs).
//! Брать отметку ДО чтения кошельков: изменилось по ходу — следующее сравнение это увидит.
//! Кто вызывает: venues/bsc_dex/quote/cycle_uni_memo.rs. От чего зависит: settings/accounts/mod.rs. Настройки: нет.

use std::sync::Arc;

use super::{Accounts, State};

/// Отметка. Держит свой снимок, поэтому его место в памяти новому не достанется.
#[derive(Clone)]
pub struct Mark(Arc<State>);

impl PartialEq for Mark {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Accounts {
    /// Отметка текущего состояния. Без замка. Ошибок нет.
    pub fn state_mark(&self) -> Mark {
        Mark(self.snap.load_full())
    }
}
