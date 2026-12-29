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
    /// Решение 770 (К27): паре не хватило канала подписки биржи (SpotPairs.cut) — стакана у неё не будет; текст — причина от адаптера.
    NoChannel(String),
    /// Решение 770: валюту (тикер) убрали из списка валют биржи: новых сделок в ней нет, идущие доводятся. Только в base_off и more.
    NotInList(String),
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
    /// Можно купить здесь через API (у биржи — пара разрешает покупку через API; у DEX — всегда). Решение 770: пара к основной валюте;
    /// закрыта она (base_off) — любая из остальных.
    pub can_buy: bool,
    /// Можно продать здесь через API (у биржи — пара разрешает продажу через API; у DEX — всегда). Решение 770: как can_buy.
    pub can_sell: bool,
    /// Пусто — монета на площадке есть. Решение 770: причины монеты и сети; причина пары к основной валюте — только если не годна ни
    /// одна пара монеты на бирже.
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

/// Основная валюта — для ссылок в `Presence::open`.
static BASE: Cash = Cash::Base;

impl Presence {
    /// Решение 770: годные пары монеты на площадке, к основной валюте — первой: валюта, можно купить, можно продать. У DEX пара одна.
    /// Ошибок нет.
    pub fn open(&self) -> impl Iterator<Item = (&Cash, bool, bool)> {
        let here = self.excluded.is_empty();
        let base = (here && self.base_off.is_empty()).then_some((&BASE, self.can_buy, self.can_sell));
        let more = self.more.iter().filter(move |m| here && m.excluded.is_empty());
        base.into_iter().chain(more.map(|m| (&m.cash, m.can_buy, m.can_sell)))
    }

    /// Решение 770: годна ли пара монеты к этой валюте. Ошибок нет.
    pub fn is_open(&self, cash: &Cash) -> bool {
        self.open().any(|(c, ..)| c == cash)
    }

    /// Решение 770: можно ли продать монету здесь в паре к этой валюте. Ошибок нет.
    pub fn sells(&self, cash: &Cash) -> bool {
        self.open().any(|(c, _, sell)| c == cash && sell)
    }

    /// Решение 770: состояние одной пары с её причинами. None — такой валюты у биржи в справочнике нет. Ошибок нет.
    pub fn pair(&self, cash: &Cash) -> Option<PairSide> {
        let mut p = if cash.is_base() {
            let open = self.base_off.is_empty();
            PairSide {
                cash: cash.clone(),
                can_buy: open && self.can_buy,
                can_sell: open && self.can_sell,
                excluded: self.base_off.clone(),
            }
        } else {
            self.more.iter().find(|m| &m.cash == cash)?.clone()
        };
        if !self.excluded.is_empty() {
            p.excluded.clone_from(&self.excluded);
        }
        Some(p)
    }

    /// Решение 770: ведёт ли биржа пару идущей сделки: пара годна, или её валюту только убрали из списка (проект, 9.4). Ошибок нет.
    pub fn serves(&self, cash: &Cash) -> bool {
        let why = if cash.is_base() { Some(&self.base_off) } else { self.more.iter().find(|m| &m.cash == cash).map(|m| &m.excluded) };
        let dropped = why.is_some_and(|w| matches!(w.as_slice(), [Exclusion::NotInList(_)]));
        self.is_open(cash) || (dropped && self.excluded.is_empty())
    }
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
    /// без него (поле cex_cex, решение 118). Решение 770: направление — на каждое сочетание годных пар обеих сторон, пары к основной
    /// валюте первыми; одна валюта — одно направление, как раньше. Пусто — у монеты нет направлений.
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
        for a in ok.iter().filter(|p| p.can_send) {
            for b in ok
                .iter()
                .filter(|p| p.can_receive && p.venue != a.venue)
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
                for (buy_cash, ..) in a.open().filter(|(_, buy, _)| *buy) {
                    for (sell_cash, ..) in b.open().filter(|(.., sell)| *sell) {
                        out.push(Direction {
                            asset: self.asset.clone(),
                            buy_on: a.venue.clone(),
                            sell_on: b.venue.clone(),
                            buy_cash: buy_cash.clone(),
                            sell_cash: sell_cash.clone(),
                        });
                    }
                }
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

    /// Решение 770: то же, если годна пара монеты к валюте `cash`. Одна валюта — как at. Ошибок нет.
    pub fn at_pair(&self, venue: &VenueId, cash: &Cash) -> Option<&Presence> {
        self.at(venue).filter(|p| p.is_open(cash))
    }
}

pub use super::registry_build::{Inputs, build, usdt_address};
