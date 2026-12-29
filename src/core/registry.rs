//! Файл: core/registry.rs
//! Что делает: справочник монет и направлений (шаг 1 ТЗ) — первичный фильтр с видимой причиной отсева:
//! монета есть на споте биржи (пара торгуется по статусу и через API, пришёл стакан); биржа выводит и принимает её
//! по сети BSC (адрес контракта сообщён); у монеты есть
//! пул с USDT на DEX; адрес контракта у биржи совпадает с адресом токена в пуле (монета узнаётся
//! по адресу контракта, а не по тикеру). Направление A→B есть, только если на A можно купить через API и вывести,
//! а на B — принять и продать через API (каждая сторона — независимо).
//! Сборка справочника (Inputs, build, usdt_address) — registry_build.rs.
//! Кто вызывает: core/engine.rs (пересобирает после событий), core/coins_view.rs (экран «Монеты»).
//! От чего зависит: core/types, market_state.rs, blacklist.rs, gateway/contract (вид площадки).
//! Настройки: нет своих (сеть BSC и котируемая монета уже приведены адаптером и ядром).

use alloy_primitives::Address;
use serde::Serialize;

use crate::core::types::{Asset, Cash, CoinBlock, CoinNetworkInfo, Direction, VenueId};

/// Почему монета не участвует на площадке (или в какой роли).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Exclusion {
    /// У монеты на бирже нет сети площадки DEX монеты (BSC, Base, Ethereum …; имя варианта — историческое).
    NoBscNetwork,
    /// Сеть есть, но биржа не сообщила адрес контракта.
    NoContract,
    /// Стакан монеты не пришёл: пары нет в справочнике пар биржи (или биржа ещё не прислала справочник),
    /// или подписка ещё не ответила.
    NoSpotBook,
    /// Пара есть в справочнике биржи, но не торгуется по статусу — код статуса так, как его отдала биржа.
    PairNotTrading(i64),
    /// Справочнику пар биржи верить нельзя — текст причины: устарел (обновление не проходит дольше
    /// venue.symbols_stale_s), порог не задан или справочник не получен (pairs_fresh.rs). По паре не торгуем.
    PairsStale(String),
    /// Пара торгуется, но через API нельзя ни купить, ни продать (у BingX — apiStateBuy и apiStateSell = false):
    /// ордер через API не пройдёт.
    NoApiTrading,
    /// Решение 254: биржа не примет на этой паре наш ордер (LIMIT с нужным timeInForce или типом из настройки) — по
    /// справочнику пар биржи (SpotPairState::order_block); текст — причина от адаптера. Монета на этой бирже не
    /// считается ни для покупки, ни для продажи.
    OrderTypeNotAccepted(String),
    /// Не известен адрес котируемой монеты площадки DEX в её сети (USDT в BSC; ни одна биржа не сообщила его) — пулы
    /// искать не с чем. Имя варианта — историческое.
    NoUsdtAddress,
    /// Пула с котируемой монетой площадки DEX (USDT в BSC, USDC на Base) для этого адреса контракта нет. Имя варианта —
    /// историческое.
    NoUsdtPool,
    /// Аудит 28.11.2026 (Base/Ethereum): у площадки DEX задан расчётный токен (dex.settlement_contract), но он не
    /// подтверждён (settlement_pool::pinned: биржи не подтвердили адрес в сети или настройка не читается) — пулы искать
    /// не с чем. Текст — причина pinned. Раньше на этом месте стояло NoUsdtAddress «не известен адрес USDT в BSC».
    NoSettlementToken(String),
    /// Пулы монеты найдены и проверены, но их состояние ещё не прочитано (решение 61) — не «пула нет».
    PoolsLoading,
    /// Пулы есть, но все исключены (крючки, проверки) — причины по пулам.
    PoolsExcluded(Vec<String>),
    /// Пула с USDT нет, а промежуточные монеты (решение 52) не заданы как надо — причина.
    IntermediateNotConfigured(String),
    /// Решение 211: у одного адреса на этой бирже несколько тикеров, и выбрать один нельзя (годны оба или ни один) —
    /// перечень тикеров. Монета на этой бирже не торгуется.
    TickerConflict(String),
    /// Решение 211, ревью К1: на этой бирже под адресом обёртки — BEP20-токен (например WBNB), а на других биржах этот
    /// адрес — нативная монета (BNB, решение 62). Разные активы: присутствие-токен не торгуется (registry_native.rs).
    NativeVsToken(String),
}

/// Монета на одной площадке.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Presence {
    pub venue: VenueId,
    /// Решение 211: тикер монеты НА ЭТОЙ площадке (у биржи — её тикер в справочнике сетей и паре; у DEX — показное
    /// имя монеты). Им площадка зовётся в запросах (core/venue_ticker.rs); монета определяется адресом.
    pub ticker: String,
    /// Название сети BSC у биржи (для вывода и депозита); у DEX — None.
    pub network: Option<String>,
    /// Можно продавать сюда (депозит открыт; у DEX — всегда).
    pub can_receive: bool,
    /// Можно выводить отсюда (вывод открыт; у DEX — всегда).
    pub can_send: bool,
    /// Можно купить здесь через API (у биржи — пара разрешает покупку через API; у DEX — всегда).
    pub can_buy: bool,
    /// Можно продать здесь через API (у биржи — пара разрешает продажу через API; у DEX — всегда).
    pub can_sell: bool,
    /// Пусто — монета на площадке есть.
    pub excluded: Vec<Exclusion>,
    /// Данные биржи о сети BSC (комиссия, минимумы, подтверждения); у DEX — None.
    pub info: Option<CoinNetworkInfo>,
    /// DEX: монета допущена только через промежуточную монету (адрес) — пула с USDT нет (решение 52).
    pub via: Option<Address>,
    /// Решение 770: остальные пары монеты на этой бирже (к другим валютам её списка). Одна валюта — пусто.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<PairSide>,
    /// Решение 770: почему закрыта пара к основной валюте, если работает другая. Одна валюта — пусто.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub base_off: Vec<Exclusion>,
}

/// Решение 770: пара монеты к одной валюте биржи.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairSide {
    pub cash: Cash,
    /// Можно купить через API.
    pub can_buy: bool,
    /// Можно продать через API.
    pub can_sell: bool,
    /// Пусто — пара торгуется.
    pub excluded: Vec<Exclusion>,
}

/// Монета справочника.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoinEntry {
    pub asset: Asset,
    pub presence: Vec<Presence>,
    /// Запись чёрного списка (заполняет engine из blacklist.rs).
    pub block: Option<CoinBlock>,
    /// Почему монету нельзя оценить (например, не заданы пороги налогов).
    pub problem: Option<String>,
    /// Почему налоги ещё не проверены (блок NotChecked): причина ожидания от DEX (CoinCheck.wait). None — не ждёт.
    pub wait: Option<String>,
    /// Почему нет направлений биржа ↔ биржа (решение 118, Я-3): налог перевода не измерен, а cex_cex.untaxed_ok не
    /// «да» (заполняет rebuild_blacklist.rs). None — направления биржа ↔ биржа строятся.
    pub cex_cex: Option<String>,
    /// Решение 214: биржи монеты, у которых venue.cex_cex = «нет» — с другими биржами направлений нет (только с DEX).
    /// Заполняет rebuild_blacklist.rs. Пусто — запретов нет.
    pub cex_cex_off: Vec<VenueId>,
    /// Решение 249: направления биржа → биржа (покупка, продажа), запрещённые списком venue.cex_cex_deny биржи покупки
    /// (одностороннее правило: список у A запрещает только A → B). Заполняет rebuild_blacklist.rs. Пусто — запретов нет.
    pub cex_cex_deny: Vec<(VenueId, VenueId)>,
}

impl CoinEntry {
    /// Площадки, где монета есть.
    pub fn venues(&self) -> Vec<VenueId> {
        self.presence
            .iter()
            .filter(|p| p.excluded.is_empty())
            .map(|p| p.venue.clone())
            .collect()
    }

    /// Рабочие направления: на A можно купить и вывести, на B — принять и продать, монета не в чёрном списке. Оба направления
    /// каждой пары считаются независимо (решение 5). Биржа ↔ биржа — только если налог перевода измерен или разрешено
    /// без него (поле cex_cex, решение 118). Пусто — у монеты нет направлений.
    pub fn directions(&self) -> Vec<Direction> {
        if self.block.is_some() || self.problem.is_some() {
            return vec![];
        }
        let ok: Vec<&Presence> = self
            .presence
            .iter()
            .filter(|p| p.excluded.is_empty())
            .collect();
        let mut out = vec![];
        for a in ok.iter().filter(|p| p.can_send && p.can_buy) {
            for b in ok
                .iter()
                .filter(|p| p.can_receive && p.can_sell && p.venue != a.venue)
            {
                // Решение 118 (Я-3): обе стороны — биржи (у DEX нет данных сети биржи), налог перевода не измерен.
                if a.info.is_some() && b.info.is_some() && self.cex_cex.is_some() {
                    continue;
                }
                // Решение 214: биржа ↔ биржа запрещена у одной из сторон (venue.cex_cex = нет).
                if a.info.is_some()
                    && b.info.is_some()
                    && (self.cex_cex_off.contains(&a.venue) || self.cex_cex_off.contains(&b.venue))
                {
                    continue;
                }
                // Решение 249: список «не взаимодействовать» биржи покупки — только направление A → B.
                if self
                    .cex_cex_deny
                    .iter()
                    .any(|(x, y)| x == &a.venue && y == &b.venue)
                {
                    continue;
                }
                out.push(Direction {
                    asset: self.asset.clone(),
                    buy_on: a.venue.clone(),
                    sell_on: b.venue.clone(),
                    buy_cash: crate::core::types::Cash::Base,
                    sell_cash: crate::core::types::Cash::Base,
                });
            }
        }
        out
    }

    /// Направления для «Живого экрана»: как directions(), но монета, у которой налоги ещё не проверены, видна (строка
    /// со статусом «налоги не проверены: причина», торговли нет — решение 30). Пусто — монету показать нельзя.
    pub fn shown_directions(&self) -> Vec<Direction> {
        if self.waits_check() {
            let mut open = self.clone();
            open.block = None;
            return open.directions();
        }
        self.directions()
    }

    /// Налоги ещё не проверены (единственная причина блокировки — NotChecked). Ошибок нет.
    pub fn waits_check(&self) -> bool {
        self.problem.is_none()
            && self
                .block
                .as_ref()
                .is_some_and(|b| b.reason == crate::core::types::BlockReason::NotChecked)
    }

    /// Данные о монете на площадке (если она там есть).
    pub fn at(&self, venue: &VenueId) -> Option<&Presence> {
        self.presence
            .iter()
            .find(|p| &p.venue == venue && p.excluded.is_empty())
    }
}

pub use super::registry_build::{Inputs, build, usdt_address};
