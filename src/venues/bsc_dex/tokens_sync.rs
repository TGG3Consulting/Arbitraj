//! Файл: venues/bsc_dex/tokens_sync.rs
//! Что делает: решение 669 — дозасев токенов вселенной рынком и якорем (Tokens::sync, tokens_universe.rs). Он зовётся перед каждым
//! проходом кругов, а нового обычно нет. Раньше каждый раз копировались все decimals рынка и заново строился весь список с
//! указателем под замком записи. Теперь:
//! - рынок и якорь прежние — выход сразу: сверяются ссылка на список рынка, монеты якоря и отпечаток карты decimals рынка (число
//!   записей и сумма по ним); замков записи и копий нет;
//! - сменился список рынка или якорь — новый список (рынок, якорь, свои) собирается вне замка и подставляется, если прежний за это время
//!   не дополнили (learn), иначе собирается ещё раз, а после TRIES раз — под замком. Привязка расчётной монеты стирается, только если список вышел другим;
//! - сменились decimals рынка — в карту вселенной пишутся только отличия, список не трогается.
//!
//! Кто вызывает: tokens_universe.rs (sync), tokens_list.rs (Seen). От чего зависит: tokens.rs, tokens_list.rs. Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, RwLock, RwLockWriteGuard};

use alloy_primitives::Address;

use super::tokens::{Token, Tokens};
use super::tokens_list::{Book, Subscription};

type Decimals = Arc<RwLock<HashMap<Address, u8>>>;

/// Сколько раз собирать список вне замка.
const TRIES: usize = 3;

/// Что рынок и якорь уже дали списку.
#[derive(Default)]
pub(super) struct Seen {
    list: Option<Given>,
    /// Карта decimals рынка и её отпечаток.
    decimals: Option<(Decimals, (usize, u64))>,
}

/// Список рынка, монеты якоря и сколько первых мест они заняли.
struct Given {
    market: Option<Arc<Book>>,
    extra: Vec<Token>,
    len: usize,
}

impl Seen {
    /// Сменилось имя на месте `i`: у монеты рынка или якоря — их список нужно дать заново. Ошибок нет.
    pub(super) fn renamed(&mut self, i: usize) {
        self.list.take_if(|g| i < g.len);
    }

    /// Тот же ли список рынка и якорь. Ошибок нет.
    fn same(&self, market: Option<&Arc<Book>>, extra: &[Token]) -> bool {
        let one = |g: &Given| g.market.as_ref().map(Arc::as_ptr) == market.map(Arc::as_ptr) && g.extra == extra;
        self.list.as_ref().is_some_and(one)
    }
}

/// Дозасев (см. шапку): `extra` — якорь. Ошибок нет.
pub(super) fn sync(t: &Tokens, market: Option<&Tokens>, extra: Vec<Token>) {
    if let Some(m) = market {
        decimals(t, &m.decimals);
    }
    let market = market.map(|m| m.list.read().unwrap_or_else(|p| p.into_inner()).tokens.clone());
    for _ in 0..TRIES {
        let held = {
            let s = t.list.read().unwrap_or_else(|p| p.into_inner());
            if s.seen.same(market.as_ref(), &extra) {
                return;
            }
            s.tokens.clone()
        };
        let next = joined(market.as_ref(), &extra, &held);
        let s = t.list.write().unwrap_or_else(|p| p.into_inner());
        if !Arc::ptr_eq(&s.tokens, &held) {
            continue; // Список дополнили: собрать заново, чтобы новое не пропало.
        }
        return put(s, next, market, extra);
    }
    // Список дополняют чаще, чем он собирается: последний раз — под замком, иначе дозасев не кончился бы.
    let s = t.list.write().unwrap_or_else(|p| p.into_inner());
    let next = joined(market.as_ref(), &extra, &s.tokens);
    put(s, next, market, extra);
}

/// Список «рынок, якорь, свои»: рыночные первыми — usdt() вселенной находит тот же контракт расчётной монеты, что рынок. Возвращает:
/// новый список (None — вышел тот же) и сколько первых мест заняли рынок и якорь.
fn joined(market: Option<&Arc<Book>>, extra: &[Token], held: &Book) -> (Option<Arc<Book>>, usize) {
    let mut next = Book::default();
    market.into_iter().flat_map(|b| b.iter()).chain(extra).for_each(|x| next.push(x.clone()));
    let len = next.len();
    held.iter().for_each(|x| next.push(x.clone()));
    ((next[..] != held[..]).then(|| Arc::new(next)), len)
}

/// Подставляет собранное. Прежний список рынка освобождается вне замка.
fn put(mut s: RwLockWriteGuard<'_, Subscription>, (next, len): (Option<Arc<Book>>, usize), market: Option<Arc<Book>>, extra: Vec<Token>) {
    if let Some(b) = next {
        (s.tokens, s.quote) = (b, None);
    }
    let old = s.seen.list.replace(Given { market, extra, len });
    drop(s);
    drop(old);
}

/// Decimals, известные рынку (не только монет его списка: и промежуточных, и пулов), — в карту вселенной. Ошибок нет.
fn decimals(t: &Tokens, market: &Decimals) {
    // Прежний отпечаток — до замка рынка: ждать список вселенной, держа decimals рынка, нельзя — их читает сделка.
    let was = {
        let s = t.list.read().unwrap_or_else(|p| p.into_inner());
        s.seen.decimals.as_ref().filter(|(x, _)| Arc::ptr_eq(x, market)).map(|(_, was)| *was)
    };
    let (now, known) = {
        let m = market.read().unwrap_or_else(|p| p.into_inner());
        let now = (m.len(), m.iter().fold(0, |sum: u64, (a, d)| sum.wrapping_add(mix(a, *d))));
        if was == Some(now) {
            return;
        }
        (now, m.iter().map(|(a, d)| (*a, *d)).collect::<Vec<_>>())
    };
    let fresh: Vec<(Address, u8)> = {
        let own = t.decimals.read().unwrap_or_else(|p| p.into_inner());
        known.into_iter().filter(|(a, d)| own.get(a) != Some(d)).collect()
    };
    if !fresh.is_empty() {
        t.decimals.write().unwrap_or_else(|p| p.into_inner()).extend(fresh);
    }
    t.list.write().unwrap_or_else(|p| p.into_inner()).seen.decimals = Some((market.clone(), now));
}

/// Вклад записи в отпечаток: сменилось число знаков у любой монеты — сумма другая. Ошибок нет.
fn mix(a: &Address, d: u8) -> u64 {
    let tail = u64::from_le_bytes(std::array::from_fn(|i| a.0[12 + i]));
    (tail | 1).wrapping_mul(u64::from(d) + 1)
}

#[cfg(test)]
#[path = "tokens_sync_tests.rs"]
mod tests;
