//! Файл: venues/bsc_dex/check/hook_news.rs
//! Что делает: решение 617 — весть о смене кода крючка каждому, кто его пулы проверяет: снимок отпечатков (check/hook_code.rs)
//! у площадки один, а проверяющих до четырёх — пробы через исполнитель и замер влияния, у рынка и у вселенной DEX ↔ DEX. У
//! каждого свой курсор по номеру смены: кто бы ни прочитал новый код первым, узнают все, и ничего не теряется, пока они
//! заняты проходом.
//! Кто вызывает: check/pass_cycle.rs, check/cycle.rs, тесты.
//! От чего зависит: check/hook_code.rs, pools/{listen, registry}.rs, tokio (watch).
//! Настройки: нет.

use std::collections::BTreeSet;

use alloy_primitives::Address;
use tokio::sync::watch;

use crate::core::types::PoolRef;

use super::super::pools::listen::Pools;
use super::hook_code;

/// Курсор одного проверяющего: смены до его создания ему не интересны — его первый проход и так берёт все пулы.
pub struct Cursor {
    venue: &'static str,
    at: u64,
    rx: watch::Receiver<u64>,
}

impl Cursor {
    /// Курсор площадки `venue` с этого момента. Ошибок нет.
    pub fn new(venue: &'static str) -> Cursor {
        let mut rx = hook_code::subscribe();
        let at = *rx.borrow_and_update();
        Cursor { venue, at, rx }
    }

    /// Крючки, чей код сменился с прошлого раза, — без ожидания. Ошибок нет.
    pub fn take(&mut self) -> BTreeSet<Address> {
        let now = *self.rx.borrow_and_update();
        let list = if now == self.at { BTreeSet::new() } else { hook_code::changed_since(self.venue, self.at) };
        self.at = now;
        list
    }

    /// Ждёт смены кода хотя бы одного крючка площадки (отмена безопасна). Ошибок нет.
    pub async fn next(&mut self) -> BTreeSet<Address> {
        loop {
            let list = self.take();
            if !list.is_empty() {
                return list;
            }
            if self.rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Пулы реестра с этими крючками. Ошибок нет.
pub fn pools(p: &Pools, hooks: &BTreeSet<Address>) -> Vec<PoolRef> {
    if hooks.is_empty() {
        return Vec::new();
    }
    let of = |e: &super::super::pools::registry::Entry| e.key.as_ref().is_some_and(|k| hooks.contains(&k.hooks()));
    p.reg.matching(of).iter().map(|e| e.pool.reference.clone()).collect()
}
