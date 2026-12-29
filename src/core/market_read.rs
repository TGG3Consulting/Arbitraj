//! Файл: core/market_read.rs
//! Что делает: чтение рыночного состояния ядра (market_state.rs): пулы «загружаются», пары и их свежесть, стаканы и
//! лучшие цены, пулы с USDT, проверки монет и пулов, каналы отправки; удаление пулов токена.
//! Кто вызывает: registry_build.rs, presence.rs, signal.rs, prices.rs, pairs_fresh.rs, subscribe.rs и др. ядра.
//! От чего зависит: market_state.rs (MarketState), core/types, gateway/events.
//! Настройки: нет.

use std::collections::HashSet;

use alloy_primitives::Address;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{
    Cash, CoinCheck, OrderBook, Pool, PoolCheck, PoolRef, SendChannelStats, Side, VenueId,
};
use crate::gateway::events::SpotPairState;

use super::market_state::MarketState;

impl MarketState {
    /// Пулы монеты на DEX найдены, но ещё не прочитаны (решение 61). Ошибок нет.
    pub fn pools_loading(&self, venue: &VenueId, token: Address) -> bool {
        self.loading.get(venue).is_some_and(|s| s.contains(&token))
    }

    /// Сколько известных пулов у этих монет на площадке (журнал подписки, решение 770). Ошибок нет.
    pub fn pools_of(&self, venue: &VenueId, coins: &HashSet<Address>) -> usize {
        let ours = |p: &&Pool| &p.venue == venue && (coins.contains(&p.token0) || coins.contains(&p.token1));
        self.pools.values().filter(ours).count()
    }

    /// Удаляет пулы токена на площадке (DEX объявил данные монеты недостоверными).
    /// Принимает: площадку, адрес токена. Возвращает: сколько пулов удалено.
    pub fn drop_pools_of(&mut self, venue: &VenueId, token: Address) -> usize {
        let before = self.pools.len();
        let mut gone = Vec::new();
        self.pools.retain(|(v, r), p| {
            let drop = v == venue && (p.token0 == token || p.token1 == token);
            if drop {
                gone.push((
                    super::market_state::pair_key(v, p.token0, p.token1),
                    r.clone(),
                ));
            }
            !drop
        });
        for (k, r) in gone {
            if let Some(s) = self.pool_pairs.get_mut(&k) {
                s.remove(&r);
                if s.is_empty() {
                    self.pool_pairs.remove(&k);
                }
            }
        }
        before - self.pools.len()
    }

    /// Есть ли у монеты торгуемая спот-пара в этой валюте на бирже — по последнему SpotPairs этой биржи (до него — нет).
    /// Не зависит от стаканов: разрыв связи и «недостоверно» список не меняют. Ошибок нет.
    pub fn spot_pair(&self, venue: &VenueId, ticker: &str, cash: &Cash) -> bool {
        self.spot
            .get(venue)
            .and_then(|s| s.get(ticker))
            .is_some_and(|all| all.contains(cash))
    }

    /// Состояние спот-пары монеты в этой валюте на бирже по последнему SpotPairs (core/presence.rs). None — биржа ещё не прислала
    /// SpotPairs или пары у монеты в справочнике биржи нет. Ошибок нет.
    pub fn pair(&self, venue: &VenueId, ticker: &str, cash: &Cash) -> Option<&SpotPairState> {
        let all = self.pairs.get(venue)?.get(ticker)?;
        all.iter().find(|p| &p.cash == cash)
    }

    /// Решение 770: почему у пары нет канала подписки (SpotPairs.cut). None — канал есть. Ошибок нет.
    pub fn no_channel(&self, venue: &VenueId, ticker: &str, cash: &Cash) -> Option<&str> {
        let all = self.cut.get(venue)?;
        all.iter().find(|(t, c, _)| t == ticker && c == cash).map(|(.., why)| why.as_str())
    }

    /// Решение 770: подписывали ли биржу с этой валютой, и ответ о её парах уже здесь. Ошибок нет.
    pub fn listed(&self, venue: &VenueId, ticker: &str) -> bool {
        self.listed.get(venue).is_some_and(|l| l.iter().any(|t| t == ticker))
    }

    /// Когда справочник пар биржи последний раз получен от неё. None — SpotPairs ещё не было. Ошибок нет.
    pub fn pairs_loaded_at(&self, venue: &VenueId) -> Option<DateTime<Utc>> {
        self.pairs_at.get(venue).copied()
    }

    /// Стакан монеты на площадке как прислала биржа. Ядро читает его через core/ask.rs (own_book, unit_book). Валюта пары
    /// (решение 770) — в ключе. None — стакана этой пары нет (не пришёл или объявлен недостоверным).
    pub fn book_raw(&self, venue: &VenueId, ticker: &str, cash: &Cash) -> Option<&OrderBook> {
        self.books.get(&(venue.clone(), ticker.to_string(), cash.clone()))
    }

    /// Решение 317 (доработка): с какого момента не менялось содержимое уровней стакана, которыми котировка набирает
    /// объём (book_still.rs). Принимает: площадку, тикер площадки, валюту пары, сторону сделки на бирже, объём в монетах, время кадра
    /// стакана адаптера, по которому сделана котировка (Quote.at).
    /// Возвращает: время последнего изменения; None — стакана, уровней или отметок нет, ИЛИ стакан ядра старше кадра
    /// котировки (страховка: адаптер обновил свой стакан, а кадр ядру не дошёл — канал полон; ядро не видело уровни,
    /// по которым посчитана цена, — «стоит» не доказано). Ошибок нет.
    pub fn book_still_since(
        &self,
        venue: &VenueId,
        ticker: &str,
        cash: &Cash,
        side: Side,
        qty: Decimal,
        quote_at: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let key = (venue.clone(), ticker.to_string(), cash.clone());
        let book = self.books.get(&key)?;
        if book.received_at < quote_at {
            return None;
        }
        self.book_marks.get(&key)?.still_since(book, side, qty)
    }

    /// Лучшая цена стакана: для покупки — лучший ask, для продажи — лучший bid. Ядро — через core/ask.rs (own_best,
    /// unit_best). None — нет уровней.
    pub fn best_raw(&self, venue: &VenueId, ticker: &str, cash: &Cash, side: Side) -> Option<Decimal> {
        let b = self.book_raw(venue, ticker, cash)?;
        let levels = match side {
            Side::Buy => &b.asks,
            Side::Sell => &b.bids,
        };
        levels.first().map(|l| l.price)
    }

    /// Цена самого глубокого уровня, до которого дойдёт объём qty (худшая цена лимитного ордера,
    /// чтобы исполнить весь объём по текущему стакану). Ядро — через core/ask.rs (own_deepest, px_deepest). None — нет
    /// стакана или глубины не хватает.
    pub fn deepest_raw(
        &self,
        venue: &VenueId,
        ticker: &str,
        cash: &Cash,
        side: Side,
        qty: Decimal,
    ) -> Option<Decimal> {
        let b = self.book_raw(venue, ticker, cash)?;
        let levels = match side {
            Side::Buy => &b.asks,
            Side::Sell => &b.bids,
        };
        let mut left = qty;
        for l in levels {
            left -= l.qty;
            if left <= Decimal::ZERO {
                return Some(l.price);
            }
        }
        None
    }

    /// Решение 227: тихая пара подтверждена по REST (решение 213, feed_watch_act.rs) — стакан пары считается свежим для
    /// худшей цены ордера (worst.rs) до until_ms (unix мс), как в котировке адаптера. Ошибок нет.
    pub fn set_quiet(&mut self, venue: &VenueId, ticker: &str, cash: &Cash, until_ms: i64) {
        self.quiet
            .insert((venue.clone(), ticker.to_string(), cash.clone()), until_ms);
    }

    /// Решение 227: до какого момента (unix мс) стакан тихой пары подтверждён. None — подтверждения не было.
    pub fn quiet_until(&self, venue: &VenueId, ticker: &str, cash: &Cash) -> Option<i64> {
        self.quiet
            .get(&(venue.clone(), ticker.to_string(), cash.clone()))
            .copied()
    }

    /// Пулы пары токенов на площадке (монета с USDT или с промежуточной монетой, решение 52).
    /// Принимает: площадку, адрес монеты, адрес второго токена.
    /// Решение 129: по индексу пары (market_state.rs pool_pairs), а не проходом всех пулов.
    pub fn usdt_pools(&self, venue: &VenueId, token: Address, usdt: Address) -> Vec<&Pool> {
        let Some(refs) = self
            .pool_pairs
            .get(&super::market_state::pair_key(venue, token, usdt))
        else {
            return Vec::new();
        };
        refs.iter()
            .filter_map(|r| self.pools.get(&(venue.clone(), r.clone())))
            .collect()
    }

    /// Снимок для сборки справочника монет (решение 129): всё, что читают registry_build.rs, presence.rs,
    /// subscribe.rs (cex_pair), pairs_fresh.rs и rebuild_blacklist.rs, — чтобы сборка шла без блокировки рынка (тик
    /// пишет в рынок на каждое событие). Стаканы — без уровней (справочнику нужно только «стакан пришёл»); каналы и
    /// очереди кошелька не копируются. Ошибок нет.
    pub fn registry_view(&self) -> MarketState {
        MarketState {
            books: self
                .books
                .iter()
                .map(|(k, b)| {
                    let head = OrderBook {
                        venue: b.venue.clone(),
                        asset: b.asset.clone(),
                        bids: vec![],
                        asks: vec![],
                        exchange_time: b.exchange_time,
                        received_at: b.received_at,
                        cash: b.cash.clone(),
                    };
                    (k.clone(), head)
                })
                .collect(),
            pools: self.pools.clone(),
            pool_pairs: self.pool_pairs.clone(),
            coin_checks: self.coin_checks.clone(),
            pool_checks: self.pool_checks.clone(),
            spot: self.spot.clone(),
            loading: self.loading.clone(),
            pairs: self.pairs.clone(),
            pairs_at: self.pairs_at.clone(),
            cut: self.cut.clone(),
            ..Default::default()
        }
    }

    /// Последняя проверка налогов монеты на площадке DEX. None — проверок ещё не было.
    pub fn coin_check(&self, venue: &VenueId, token: Address) -> Option<&CoinCheck> {
        self.coin_checks.get(&(venue.clone(), token))
    }

    /// Последняя проверка крючка пула. None — проверок не было.
    pub fn pool_check(&self, venue: &VenueId, pool: &PoolRef) -> Option<&PoolCheck> {
        self.pool_checks.get(&(venue.clone(), pool.clone()))
    }

    /// Последнее состояние всех каналов отправки (для экрана «Каналы отправки»).
    pub fn channels(&self) -> Vec<SendChannelStats> {
        self.channels.values().cloned().collect()
    }
}
