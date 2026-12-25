//! Файл: venues/bsc_dex/tokens_list.rs
//! Что делает: решение 669 — список токенов адаптера (tokens.rs) с указателем по адресу. Тикер по адресу искался перебором списка;
//! у вселенной в списке сотни тысяч монет, и поиск шёл десятки миллисекунд под замком, общим с котировкой. Порядок списка и
//! ответы прежние: адрес в списке один (первый из повторов), тикер ищется по порядку (tokens.rs by_ticker, usdt).
//! Состав меняется только здесь — указатель не расходится со списком.
//! Кто вызывает: tokens.rs, tokens_universe.rs. От чего зависит: tokens.rs (Token), fast_hash.rs. Настройки: нет.

use std::collections::HashSet;

use alloy_primitives::Address;

use super::fast_hash::FastMap;
use super::tokens::Token;

/// Токены и расчётная монета подписки.
#[derive(Default)]
pub(super) struct Subscription {
    /// Читать можно, менять — только функциями этого файла.
    pub(super) tokens: Vec<Token>,
    /// Успешная привязка текущей подписки и поколения настроек. Обновление подписки стирает её под тем же замком.
    pub(super) quote: Option<(&'static str, u64, Address)>,
    at: FastMap<Address, usize>,
}

impl Subscription {
    /// Новый список: один адрес — одна запись, первая из повторов. Ошибок нет.
    pub(super) fn of(list: impl IntoIterator<Item = Token>) -> Subscription {
        let mut s = Subscription::default();
        list.into_iter().for_each(|t| s.push(t));
        s
    }

    /// Токен по адресу. Ошибок нет.
    pub(super) fn find(&self, a: &Address) -> Option<&Token> {
        self.at.get(a).map(|&i| &self.tokens[i])
    }

    /// В конец списка; адрес уже есть — ничего. Ошибок нет.
    fn push(&mut self, t: Token) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.at.entry(t.address) {
            e.insert(self.tokens.len());
            self.tokens.push(t);
        }
    }

    /// Решение 638: новые — в конец по порядку, безымянный (тикер — полный адрес) получает имя, известный тикер остаётся; из
    /// повторов одного адреса действует первый. Ошибок нет.
    pub(super) fn learn(&mut self, list: impl IntoIterator<Item = Token>) {
        let mut seen = HashSet::new();
        for t in list.into_iter().filter(|t| seen.insert(t.address)) {
            match self.at.get(&t.address).copied() {
                Some(i) if self.tokens[i].ticker == format!("{:#x}", t.address) => self.tokens[i].ticker = t.ticker,
                Some(_) => {}
                None => self.push(t),
            }
        }
    }
}
