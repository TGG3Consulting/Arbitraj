//! Файл: venues/bsc_dex/tokens_list.rs
//! Что делает: решение 669 — список токенов адаптера (tokens.rs) с указателем по адресу. Тикер по адресу искался перебором списка;
//! у вселенной в списке сотни тысяч монет, и поиск шёл десятки миллисекунд под замком, общим с котировкой. Порядок списка и
//! ответы прежние: адрес в списке один (первый из повторов), тикер ищется по порядку (tokens.rs by_ticker, usdt).
//!
//! Список и указатель (Book) не меняются, пока их кто-то держит: снимок котировки (tokens.rs pinned) — ещё одна ссылка на
//! готовый, без копии и без построения указателя. Меняется список, только когда пришла новая монета или имя (learn) или новая
//! подписка (of): никто не держит — на месте, держат — копия готовится вне замка, котировка её не ждёт.
//! Кто вызывает: tokens.rs, tokens_universe.rs. От чего зависит: tokens.rs (Token), fast_hash.rs. Настройки: нет.

use std::collections::HashSet;
use std::ops::Deref;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;

use super::fast_hash::FastMap;
use super::tokens::Token;

/// Список по порядку и указатель по адресу. Читается как срез токенов.
#[derive(Clone, Default)]
pub(super) struct Book {
    tokens: Vec<Token>,
    at: FastMap<Address, usize>,
}

impl Deref for Book {
    type Target = [Token];

    fn deref(&self) -> &[Token] {
        &self.tokens
    }
}

/// Токены и расчётная монета подписки.
#[derive(Default)]
pub(super) struct Subscription {
    pub(super) tokens: Arc<Book>,
    /// Успешная привязка текущей подписки и поколения настроек. Обновление подписки стирает её под тем же замком.
    pub(super) quote: Option<(&'static str, u64, Address)>,
}

impl Subscription {
    /// Новый список: один адрес — одна запись, первая из повторов. Ошибок нет.
    pub(super) fn of(list: impl IntoIterator<Item = Token>) -> Subscription {
        let mut b = Book::default();
        list.into_iter().for_each(|t| b.push(t));
        Subscription { tokens: Arc::new(b), quote: None }
    }

    /// Снимок: тот же список, без копии; привязка расчётной монеты — своя. Ошибок нет.
    pub(super) fn snapshot(list: &RwLock<Subscription>) -> Subscription {
        Subscription { tokens: list.read().unwrap_or_else(|p| p.into_inner()).tokens.clone(), quote: None }
    }

    /// Забрать список; здесь остаётся пустой. Ошибок нет.
    pub(super) fn take(&mut self) -> Vec<Token> {
        Arc::try_unwrap(std::mem::take(self).tokens).map_or_else(|b| b.tokens.clone(), |b| b.tokens)
    }
}

/// Решение 638: увиденные токены `given` — в список (Book::learn). Ничего нового — список не трогается. Ошибок нет.
pub(super) fn learn(list: &RwLock<Subscription>, given: &[Token]) {
    loop {
        let held = list.read().unwrap_or_else(|p| p.into_inner()).tokens.clone();
        if !given.iter().any(|t| held.lacks(t)) {
            return;
        }
        drop(held); // Своя ссылка мешала бы менять на месте.
        let held = {
            let mut s = list.write().unwrap_or_else(|p| p.into_inner());
            match Arc::get_mut(&mut s.tokens) {
                Some(b) => return b.learn(given),
                None => s.tokens.clone(),
            }
        };
        let mut next = Book::clone(&held);
        next.learn(given);
        let mut s = list.write().unwrap_or_else(|p| p.into_inner());
        if Arc::ptr_eq(&s.tokens, &held) {
            s.tokens = Arc::new(next);
            return;
        }
    }
}

impl Book {
    /// Токен по адресу. Ошибок нет.
    pub(super) fn find(&self, a: &Address) -> Option<&Token> {
        self.at.get(a).map(|&i| &self.tokens[i])
    }

    /// Изменит ли токен список: адреса нет или он безымянный (тикер — полный адрес), а имя другое. Ошибок нет.
    fn lacks(&self, t: &Token) -> bool {
        self.find(&t.address).is_none_or(|x| x.ticker != t.ticker && bare(x))
    }

    /// В конец списка; адрес уже есть — ничего. Ошибок нет.
    fn push(&mut self, t: Token) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.at.entry(t.address) {
            e.insert(self.tokens.len());
            self.tokens.push(t);
        }
    }

    /// Новые — в конец по порядку, безымянный получает имя, известный тикер остаётся; из повторов одного адреса действует
    /// первый. Ошибок нет.
    fn learn(&mut self, given: &[Token]) {
        let mut seen = HashSet::new();
        for t in given.iter().filter(|t| seen.insert(t.address)) {
            match self.at.get(&t.address).copied() {
                Some(i) if bare(&self.tokens[i]) => self.tokens[i].ticker.clone_from(&t.ticker),
                Some(_) => {}
                None => self.push(t.clone()),
            }
        }
    }
}

/// Безымянный: тикер — полный адрес. Ошибок нет.
fn bare(t: &Token) -> bool {
    t.ticker == format!("{:#x}", t.address)
}
