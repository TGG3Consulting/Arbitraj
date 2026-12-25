//! Файл: venues/bsc_dex/tokens_list.rs
//! Что делает: решение 669 — список токенов адаптера (tokens.rs) с указателем по адресу. Тикер по адресу искался перебором списка;
//! у вселенной в списке сотни тысяч монет, и поиск шёл десятки миллисекунд под замком, общим с котировкой. Порядок списка и
//! ответы прежние: адрес в списке один (первый из повторов), тикер ищется по порядку (tokens.rs by_ticker, usdt).
//!
//! Список и указатель (Book) не меняются, пока их кто-то держит: снимок котировки (tokens.rs pinned) — ещё одна ссылка на
//! готовый, без копии и без построения указателя. Меняется список, только когда пришла новая монета или имя (learn), сменился рынок
//! (tokens_sync.rs) или подписка (of): никто не держит — на месте, держат — копия готовится вне замка, котировка её не ждёт.
//! Кто вызывает: tokens.rs, tokens_universe.rs, tokens_sync.rs. От чего зависит: tokens.rs (Token), tokens_sync.rs (Seen), fast_hash.rs.
//! Настройки: нет.

use std::collections::HashSet;
use std::ops::Deref;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;

use super::fast_hash::FastMap;
use super::tokens::Token;
use super::tokens_sync::Seen;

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
    /// Что рынок и якорь уже дали этому списку (tokens_sync.rs); новая подписка стирает.
    pub(super) seen: Seen,
}

impl Subscription {
    /// Новый список: один адрес — одна запись, первая из повторов. Ошибок нет.
    pub(super) fn of(list: impl IntoIterator<Item = Token>) -> Subscription {
        let mut b = Book::default();
        list.into_iter().for_each(|t| b.push(t));
        Subscription { tokens: Arc::new(b), ..Default::default() }
    }

    /// Снимок: тот же список, без копии; привязка расчётной монеты — своя. Ошибок нет.
    pub(super) fn snapshot(list: &RwLock<Subscription>) -> Subscription {
        Subscription { tokens: list.read().unwrap_or_else(|p| p.into_inner()).tokens.clone(), ..Default::default() }
    }

    /// Имена получили токены не раньше места `first`: по тикеру расчётной монеты первым может стать другой — привязка ищется
    /// заново; имя сменилось у монеты рынка или якоря — следующий sync вернёт своё. Ошибок нет.
    fn renamed(&mut self, first: Option<usize>) {
        if let Some(i) = first {
            self.quote = None;
            self.seen.renamed(i);
        }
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
        let mut s = list.write().unwrap_or_else(|p| p.into_inner());
        if let Some(b) = Arc::get_mut(&mut s.tokens) {
            let first = b.learn(given);
            return s.renamed(first);
        }
        let held = s.tokens.clone();
        drop(s);
        let mut next = Book::clone(&held);
        let first = next.learn(given);
        let mut s = list.write().unwrap_or_else(|p| p.into_inner());
        if Arc::ptr_eq(&s.tokens, &held) {
            s.tokens = Arc::new(next);
            return s.renamed(first);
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
    pub(super) fn push(&mut self, t: Token) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.at.entry(t.address) {
            e.insert(self.tokens.len());
            self.tokens.push(t);
        }
    }

    /// Новые — в конец по порядку, безымянный получает имя, известный тикер остаётся; из повторов одного адреса действует
    /// первый. Возвращает: первое место, где сменилось имя. Ошибок нет.
    fn learn(&mut self, given: &[Token]) -> Option<usize> {
        let (mut seen, mut first) = (HashSet::new(), None);
        for t in given.iter().filter(|t| seen.insert(t.address)) {
            match self.at.get(&t.address).copied() {
                Some(i) if self.tokens[i].ticker != t.ticker && bare(&self.tokens[i]) => {
                    self.tokens[i].ticker.clone_from(&t.ticker);
                    first = Some(first.map_or(i, |f: usize| f.min(i)));
                }
                Some(_) => {}
                None => self.push(t.clone()),
            }
        }
        first
    }
}

/// Безымянный: тикер — полный адрес. Ошибок нет.
fn bare(t: &Token) -> bool {
    t.ticker == format!("{:#x}", t.address)
}
