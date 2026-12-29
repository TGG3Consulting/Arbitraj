//! Файл: core/sub_state.rs
//! Что делает: состояние подписок площадок на рыночные данные (для core/subscribe.rs): на что подписана площадка,
//! идёт ли у неё подписка сейчас, последняя причина сбоя. Чистая логика без ожиданий — проверяется тестом.
//! Правила: одна подписка площадки за раз (пересборка не ждёт долгую подписку DEX и не запускает вторую); сбой —
//! одна запись в журнал на причину (та же причина при повторе — без записи); после сбоя повтор — по следующему толчку
//! пересборки (событие рынка, изменение любой настройки — rebuild.rs), а не по кругу.
//! Решение 196: reset — забыть подписку площадки (поток молчит при включении биржи или «Проверить подключение» —
//! следующая пересборка подпишет заново); held — выключенная площадка, чья подписка держится до закрытия её сделок.
//! Решение 542: invalidate — как reset, и итог идущей подписки не запоминается (сменили venue.quote_asset).
//! Кто вызывает: core/subscribe.rs, core/rebuild.rs (any_failed), core/feed_live.rs (reset), core/feed_hold.rs (held),
//! core/quote_switch.rs (invalidate).
//! От чего зависит: core/types, gateway/contract.rs (VenueKind).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::core::types::{Pair, VenueId};
use crate::gateway::contract::VenueKind;

/// Что писать в журнал по итогу подписки.
#[derive(Debug, PartialEq, Eq)]
pub enum Note {
    /// Подписка удалась — запись «Подписка на рыночные данные: N монет».
    Subscribed(usize),
    /// Сбой с новой причиной — запись Warn.
    Failed(String),
    /// Сбой с той же причиной, что и прошлый, — без записи.
    Same,
}

/// Подписки всех площадок.
#[derive(Default)]
pub struct SubState {
    /// На что площадка подписана (после успешной подписки): пары и набор валют (решение 770, subscribe_pairs.rs).
    have: HashMap<VenueId, (Vec<Pair>, Vec<String>)>,
    /// Подписка площадки идёт прямо сейчас.
    busy: HashSet<VenueId>,
    /// Последняя причина сбоя подписки площадки (до успеха).
    failed: HashMap<VenueId, String>,
    /// Решение 770: справочник пар (время получения), по которому биржу уже подписывали заново ради места в каналах, — второй раз по нему нельзя.
    seated: HashMap<VenueId, DateTime<Utc>>,
    /// Решение 196: выключенные площадки, чья подписка держится до закрытия идущих сделок.
    held: HashSet<VenueId>,
    /// Решение 542: площадки, чью подписку сбросили (invalidate), пока она шла, — её итог не запоминается.
    redo: HashSet<VenueId>,
}

impl SubState {
    /// Начать ли подписку площадки на `want`: нет — если подписка уже идёт или площадка подписана ровно на это.
    /// Да — площадка отмечается занятой до done. Решение 770: порядок пар и валют не в счёт — сделка началась или кончилась, её пара сменила
    /// место, а стаканы не гаснут; `loaded` — набор валют адаптера. У биржи пара — и тикер: стакан подписан по нему, и новое имя монеты при
    /// том же адресе — новая подписка (критик П3.2, О1); у DEX тикер — для показа, монета — адрес. Ошибок нет.
    pub fn begin(&mut self, venue: &VenueId, kind: VenueKind, want: &[Pair], loaded: &[String]) -> bool {
        if self.busy.contains(venue) {
            return false;
        }
        let same = match self.have.get(venue) {
            Some((pairs, had)) => same(kind, pairs, want) && set(had) == set(loaded),
            None => want.is_empty(),
        };
        if same && !self.failed.contains_key(venue) {
            return false;
        }
        self.busy.insert(venue.clone());
        true
    }

    /// Решение 770 (критик П3.2, О4): набор прежний, а порядок мест новый — запомнить его. Возвращает: отдать ли порядок адаптеру; нет —
    /// подписка идёт, её нет или порядок тот же. Ошибок нет.
    pub fn moved(&mut self, venue: &VenueId, want: &[Pair]) -> bool {
        if self.busy.contains(venue) {
            return false;
        }
        let Some((had, _)) = self.have.get_mut(venue).filter(|(had, _)| had != want) else { return false };
        *had = want.to_vec();
        true
    }

    /// Решение 770 (критик П3.2, М5): подписать биржу заново ради места в каналах — один раз на приход справочника пар. Принимает: площадку,
    /// время получения справочника. Возвращает: можно ли; да — прежняя подписка забыта. Ошибок нет.
    pub fn reseat(&mut self, venue: &VenueId, listed: DateTime<Utc>) -> bool {
        if self.busy.contains(venue) || self.seated.insert(venue.clone(), listed) == Some(listed) {
            return false;
        }
        self.reset(venue)
    }

    /// Итог подписки площадки на `want`. Принимает: площадку, пары и набор валют, Ok или текст сбоя.
    /// Возвращает: что писать в журнал. Ошибок нет.
    pub fn done(&mut self, venue: &VenueId, (want, loaded): (Vec<Pair>, Vec<String>), res: Result<(), String>) -> Note {
        self.busy.remove(venue);
        match res {
            Ok(()) => {
                let n = want.len();
                // Решение 542: пока шла подписка, её сбросили (invalidate) — следующая пересборка подпишет заново.
                if !self.redo.remove(venue) {
                    self.have.insert(venue.clone(), (want, loaded));
                }
                self.failed.remove(venue);
                Note::Subscribed(n)
            }
            Err(why) => {
                self.redo.remove(venue);
                self.have.remove(venue);
                if self.failed.get(venue) == Some(&why) {
                    Note::Same
                } else {
                    self.failed.insert(venue.clone(), why.clone());
                    Note::Failed(why)
                }
            }
        }
    }

    /// Решение 196: забыть подписку площадки (на что подписана и причину сбоя), чтобы следующая пересборка подписала
    /// её заново тем же порядком, что при запуске. Идущую подписку не трогает. Возвращает: была ли подписка. Ошибок нет.
    pub fn reset(&mut self, venue: &VenueId) -> bool {
        self.failed.remove(venue);
        self.have.remove(venue).is_some_and(|(v, _)| !v.is_empty())
    }

    /// Решение 542: как reset, и идущая сейчас подписка тоже не считается итогом (её итог не запоминается) —
    /// следующая пересборка подписывает площадку заново. Для смены venue.quote_asset (core/quote_switch.rs): прежняя
    /// подписка — по справочнику пар прежней валюты. Ошибок нет.
    pub fn invalidate(&mut self, venue: &VenueId) {
        self.reset(venue);
        if self.busy.contains(venue) {
            self.redo.insert(venue.clone());
        }
    }

    /// На что площадка подписана сейчас (None — подписки не было или сброшена). Ошибок нет.
    pub fn have(&self, venue: &VenueId) -> Option<&[Pair]> {
        self.have.get(venue).map(|(v, _)| v.as_slice())
    }

    /// Решение 770: набор валют, с которым площадка подписана сейчас; подписки нет — пусто. Ошибок нет.
    pub fn loaded(&self, venue: &VenueId) -> &[String] {
        self.have.get(venue).map_or(&[], |(_, q)| q.as_slice())
    }

    /// Решение 196: отметить, держится ли подписка выключенной площадки. Возвращает: изменилось ли (было держится —
    /// стало нет и наоборот), для одной записи в журнал на переход. Ошибок нет.
    pub fn hold(&mut self, venue: &VenueId, on: bool) -> bool {
        if on {
            self.held.insert(venue.clone())
        } else {
            self.held.remove(venue)
        }
    }

    /// Держится ли подписка выключенной площадки (решение 196). Ошибок нет.
    pub fn is_held(&self, venue: &VenueId) -> bool {
        self.held.contains(venue)
    }

    /// Есть ли площадка, чья подписка не удалась (тогда любое изменение настроек — повод повторить). Ошибок нет.
    pub fn any_failed(&self) -> bool {
        !self.failed.is_empty()
    }
}

/// Те же ли пары, в любом порядке: у биржи — тикер, валюта, адрес и сеть, у DEX — монета (адрес). Ошибок нет.
fn same(kind: VenueKind, a: &[Pair], b: &[Pair]) -> bool {
    let named = |p: &'_ Pair| (kind == VenueKind::Cex).then(|| p.ticker.clone());
    let all = |x: &[Pair]| x.iter().map(|p| (p.clone(), named(p))).collect::<HashSet<_>>();
    a.len() == b.len() && all(a) == all(b)
}

/// Набор без порядка: его задаёт порядок списка в настройке, он ни на что не влияет. Ошибок нет.
fn set(all: &[String]) -> HashSet<&String> {
    all.iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CEX: VenueKind = VenueKind::Cex;

    fn a(t: &str) -> Pair {
        Pair::for_test_coin(t)
    }

    fn only(t: &str) -> (Vec<Pair>, Vec<String>) {
        (vec![a(t)], vec![])
    }

    /// Решение 770: место пары в списке сменилось — подписка прежняя; новая пара или набор валют — заново.
    #[test]
    fn order_does_not_resubscribe_but_set_does() {
        let v = VenueId("phemex".into());
        let mut s = SubState::default();
        let usdc = || vec!["USDC".to_string()];
        assert!(s.begin(&v, CEX, &[a("RWA"), a("CAKE")], &usdc()));
        s.done(&v, (vec![a("RWA"), a("CAKE")], usdc()), Ok(()));
        assert!(!s.begin(&v, CEX, &[a("CAKE"), a("RWA")], &usdc()));
        assert!(s.begin(&v, CEX, &[a("CAKE"), a("RWA")], &[]));
        s.done(&v, (vec![a("CAKE"), a("RWA")], vec![]), Ok(()));
        assert!(s.begin(&v, CEX, &[a("CAKE"), a("BNB")], &[]));
    }

    /// Критик П3.2, О1: та же монета (адрес) под новым тикером: у биржи — подписка заново, хотя место в списке прежнее; у DEX — нет. Новый
    /// адрес при том же тикере — заново у обеих. М1: порядок валют набора подписку не поднимает.
    #[test]
    fn new_ticker_of_same_address_resubscribes_exchange() {
        let coin = |t: &str, b: u8| {
            let contract = Some(alloy_primitives::Address::repeat_byte(b));
            Pair::for_test(&crate::core::types::Asset { chain: None, ticker: t.into(), contract }, crate::core::types::Cash::Base)
        };
        let two = |x: &str, y: &str| vec![x.to_string(), y.to_string()];
        for (kind, again) in [(CEX, true), (VenueKind::Dex, false)] {
            let v = VenueId("bingx".into());
            let mut s = SubState::default();
            let old = vec![coin("NMT", 1), coin("RWA", 2)];
            s.done(&v, (old, two("USDC", "FDUSD")), Ok(()));
            assert!(!s.begin(&v, kind, &[coin("RWA", 2), coin("NMT", 1)], &two("FDUSD", "USDC")), "порядок — не новая подписка");
            assert_eq!(s.begin(&v, kind, &[coin("NETMIND", 1), coin("RWA", 2)], &two("USDC", "FDUSD")), again);
            s.reset(&v);
            s.done(&v, (vec![coin("RWA", 2)], vec![]), Ok(()));
            assert!(s.begin(&v, kind, &[coin("RWA", 3)], &[]), "другой адрес");
        }
    }

    /// Критик П3.2, О4: новый порядок того же набора отдаётся адаптеру один раз; пока подписка идёт — нет.
    #[test]
    fn new_order_is_told_once() {
        let v = VenueId("phemex".into());
        let mut s = SubState::default();
        assert!(!s.moved(&v, &[a("RWA")]), "подписки нет");
        s.begin(&v, CEX, &[a("RWA"), a("CAKE")], &[]);
        assert!(!s.moved(&v, &[a("CAKE"), a("RWA")]), "подписка идёт");
        s.done(&v, (vec![a("RWA"), a("CAKE")], vec![]), Ok(()));
        assert!(!s.moved(&v, &[a("RWA"), a("CAKE")]));
        assert!(s.moved(&v, &[a("CAKE"), a("RWA")]) && !s.moved(&v, &[a("CAKE"), a("RWA")]));
        assert_eq!(s.have(&v).unwrap(), [a("CAKE"), a("RWA")]);
    }

    /// Критик П3.2, М5: подписка заново ради мест — один раз на приход справочника пар.
    #[test]
    fn reseat_once_per_listing() {
        let v = VenueId("phemex".into());
        let mut s = SubState::default();
        let at = |h: i64| DateTime::from_timestamp(h * 3600, 0).unwrap();
        s.done(&v, only("RWA"), Ok(()));
        assert!(s.reseat(&v, at(1)) && s.have(&v).is_none());
        s.done(&v, only("RWA"), Ok(()));
        assert!(!s.reseat(&v, at(1)) && s.have(&v).is_some(), "тот же справочник");
        assert!(s.reseat(&v, at(2)));
        s.begin(&v, CEX, &[a("RWA")], &[]);
        assert!(!s.reseat(&v, at(3)), "подписка идёт");
    }

    /// Решение 196: подписка на тот же список не повторяется, после reset — повторяется; hold — переходы.
    #[test]
    fn reset_forces_resubscribe_and_hold_transitions() {
        let v = VenueId("bitget".into());
        let mut s = SubState::default();
        assert!(s.begin(&v, CEX, &[a("RWA")], &[]));
        s.done(&v, only("RWA"), Ok(()));
        assert!(!s.begin(&v, CEX, &[a("RWA")], &[]), "тот же список — без подписки");
        assert!(s.reset(&v), "подписка была");
        assert!(s.have(&v).is_none());
        assert!(s.begin(&v, CEX, &[a("RWA")], &[]), "после reset — подписка заново");
        s.done(&v, only("RWA"), Ok(()));
        assert!(s.hold(&v, true));
        assert!(!s.hold(&v, true), "уже держится");
        assert!(s.hold(&v, false));
        assert!(!s.hold(&v, false));
    }

    /// Решение 542: invalidate во время подписки — её итог не запоминается, тот же список подписывается заново;
    /// без идущей подписки — как reset.
    #[test]
    fn invalidate_while_busy_forces_resubscribe() {
        let v = VenueId("gate".into());
        let mut s = SubState::default();
        assert!(s.begin(&v, CEX, &[a("RWA")], &[]));
        s.invalidate(&v);
        assert_eq!(s.done(&v, only("RWA"), Ok(())), Note::Subscribed(1));
        assert!(s.have(&v).is_none());
        assert!(
            s.begin(&v, CEX, &[a("RWA")], &[]),
            "после invalidate — подписка заново"
        );
        s.done(&v, only("RWA"), Ok(()));
        s.invalidate(&v);
        assert!(
            s.begin(&v, CEX, &[a("RWA")], &[]),
            "invalidate без идущей подписки — как reset"
        );
    }
}
