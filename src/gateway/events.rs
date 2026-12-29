//! Файл: gateway/events.rs
//! Что делает: события, которые адаптеры шлют в шлюз, а шлюз — ядру и интерфейсу.
//! Кто вызывает: адаптеры (события адаптера — в канал из subscribe_market), шлюз (подключение и ошибки).
//! От чего зависит: core/types, gateway/errors.
//! Настройки: нет.
//!
//! Это стык: менять только через запрос на изменение стыка (docs/AGENTS.md).

use alloy_primitives::Address;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{
    BalanceChange, Cash, CoinCheck, ExitGap, OrderBook, Pool, PoolCheck, SendChannelStats, VenueId,
    WalletQueue,
};

use super::errors::GatewayError;

/// Непрозрачное имя источника внутри одной площадки. Имена назначает адаптер.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(String);
impl SourceId {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }
}

/// Формат прежних событий единственного поставщика, до появления поля source.
fn legacy_rfq_source() -> SourceId {
    SourceId::new("Hashflow")
}

/// Событие от адаптера в канал, переданный в subscribe_market: рынок (стакан, пул) и то,
/// что решает, можно ли торговать монетой (проверка налогов, крючков, состояние каналов отправки).
/// Ядро обновляет своё состояние и передаёт всё в интерфейс (api/ws.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MarketEvent {
    /// Полный актуальный стакан монеты (адаптер сам собирает его из снимка и обновлений).
    Book(OrderBook),
    /// Снимок односетевых индикативных рынков RFQ. Адрес исходной котируемой валюты и направления подтверждены API.
    RfqMarkets {
        #[serde(default = "legacy_rfq_source")]
        source: SourceId,
        venue: VenueId,
        quote: alloy_primitives::Address,
        markets: std::collections::BTreeMap<alloy_primitives::Address, (bool, bool)>,
        expires_ms: i64,
    },
    /// Актуальное состояние пула DEX.
    Pool(Pool),
    /// Площадка сообщила, что данные по монете больше недостоверны
    /// (разрыв последовательности, переподключение). Ядро считает данные устаревшими.
    /// address — адрес контракта монеты BSC (решение 211, ревью В2): DEX знает монету по адресу и заполняет его —
    /// ядро ищет монету по адресу; биржа адреса в событии не знает (None) — ядро ищет по (площадка, тикер площадки).
    /// cash — валюта пары, чей стакан недостоверен (решение 770): стакан другой пары той же монеты остаётся; DEX — Base.
    Invalidated {
        venue: VenueId,
        ticker: String,
        address: Option<alloy_primitives::Address>,
        #[serde(default, skip_serializing_if = "Cash::is_base")]
        cash: Cash,
    },
    /// DEX: проверка налогов монеты закончилась или изменилась (решение 30).
    /// NotChecked — проверка началась, торговать нельзя.
    CoinCheck(CoinCheck),
    /// DEX: проверка влияния крючка пула группы B/C (решение 32).
    PoolCheck(PoolCheck),
    /// DEX: состояние и счётчики канала отправки изменились (решения 41–42).
    SendChannel(SendChannelStats),
    /// DEX: состояние очереди транзакций кошелька изменилось (остановлена до ручной проверки, снята, занята).
    WalletQueue(WalletQueue),
    /// DEX: итог асинхронной записи состояния кошелька (решение 497, W1) — тревога и ворота ядра.
    WalletPersist(crate::core::types::WalletPersist),
    /// Биржа: монеты подписки, у которых есть торгуемая спот-пара (статус пары — из API биржи, и через API можно
    /// купить или продать хотя бы в одну сторону). Ядро подписывает DEX только на монеты с такой парой
    /// (core/subscribe.rs): пулы монет, которыми нельзя торговать на бирже, не слушаются.
    /// pairs — состояние пары каждой монеты подписки, у которой пара есть в справочнике биржи (нет в pairs — пары нет):
    /// по нему справочник ядра ставит причину отсева и закрывает направления по сторонам (core/presence.rs).
    /// Биржа шлёт событие при каждой подписке и после каждой попытки обновить справочник пар (удачной или нет).
    /// loaded_at — когда справочник пар последний раз успешно получен от биржи: по нему ядро видит устаревший
    /// справочник (обновление не проходит) и не торгует по нему (core/pairs_fresh.rs, venue.symbols_stale_s).
    /// Решение 770: одно событие несёт пары ВСЕХ валют биржи сразу (SpotPairState::cash) и заменяет прежний список целиком.
    /// tickers — монеты с торгуемой парой к основной валюте; у пар в другой валюте то же условие ядро читает из pairs.
    /// cut — пары, которым не хватило канала подписки: тикер, валюта, причина.
    SpotPairs {
        venue: VenueId,
        tickers: Vec<String>,
        pairs: Vec<SpotPairState>,
        loaded_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cut: Vec<(String, Cash, String)>,
    },
    /// Решение 770: подписка биржи со списком валют принята. Шлёт само ядро (core/subscribe.rs) тем же каналом, после ответа адаптера: SpotPairs
    /// этой подписки уже впереди — пары, которой в нём нет, у биржи нет. `loaded` — валюты подписки, кроме основной.
    Listed { venue: VenueId, loaded: Vec<String> },
    /// DEX: полный проход проверки налогов закончен (первый после подписки — ядро шлёт одно сводное coin.check_done).
    CheckPass {
        venue: VenueId,
        /// Сколько монет: налоги известны, проверка не прошла, ждут достоверного пула, не задана настройка.
        ok: usize,
        failed: usize,
        waiting: usize,
        not_configured: usize,
        /// Сколько монет, чьи пулы застряли (ждут незаданную настройку): их первая проверка — позже, сводку не держат.
        loading: usize,
    },
    /// Сообщение адаптера для уведомлений: код события из notify/catalog.rs и текст (ядро шлёт, если событие включено).
    Notice {
        venue: VenueId,
        code: String,
        text: String,
    },
    /// DEX: монеты, у которых пулы найдены и проверены, но состояние ещё не прочитано (решение 61) — полный список,
    /// заменяет прежний. Ядро показывает «пулы найдены, загружаются», а не «нет пула с USDT».
    PoolsLoading { venue: VenueId, coins: Vec<Address> },
    /// Изменение баланса площадки или кошелька по событию (решение 76): поступление перевода, свой обмен или вывод,
    /// постороннее изменение. Ядро закрывает им ожидаемое зачисление перевода (core/credit_watch.rs). Адаптер шлёт
    /// каждое изменение, которое видит, — только окончательное по правилам площадки (у кошелька — после
    /// send.deposit_confirmations блоков); снимок балансов (не изменение) не шлёт.
    Balance(BalanceChange),
    /// Решение 248: продажа выхода DEX откатилась «мало на выходе», реальный выход замерен (адаптер DEX) — ядро
    /// закрывает монету для новых входов, если замер ниже модели больше guard.exit_gap_pct (core/exit_gap.rs).
    ExitGap(ExitGap),
}

/// Состояние спот-пары монеты на бирже (из справочника пар биржи) — для справочника ядра (core/presence.rs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotPairState {
    pub ticker: String,
    /// Код статуса пары так, как его отдаёт биржа (для показа: «пара не торгуется (status N)»).
    pub status: i64,
    /// Пара торгуется по статусу (что значит каждый код — знает только адаптер, по документации биржи).
    pub online: bool,
    /// Через API можно покупать (у BingX — apiStateBuy).
    pub api_buy: bool,
    /// Через API можно продавать (у BingX — apiStateSell).
    pub api_sell: bool,
    /// Шаг количества монеты (у BingX — stepSize): количество ордера округляется вниз до него (решение 66).
    pub step_size: Decimal,
    /// Минимальная сумма ордера в котируемой монете (у BingX — minNotional). None — биржа не сообщила.
    pub min_notional: Option<Decimal>,
    /// Максимальная сумма ордера (у BingX — maxNotional). None — биржа не сообщила.
    pub max_notional: Option<Decimal>,
    /// Наименьшее и наибольшее количество ордера (у BingX — minQty, maxQty). Соблюдаются вместе с суммой (решение 66):
    /// в docs-v3 поля помечены устаревшими, в api-ai-skills — обычные поля, в живом ответе minQty ≠ minNotional / price.
    pub min_qty: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    /// Решение 254: биржа не примет на этой паре наш ордер (LIMIT с нужным timeInForce / типом из настройки) — по полям
    /// справочника пар (у XT — orderTypes и timeInForces, у Binance и MEXC — orderTypes). Текст — причина, та же, что
    /// у проверки перед ордером (order_rules адаптера). None — примет или справочник биржи таких полей не отдаёт.
    /// Ядро такую пару не берёт в расчёт ни для покупки, ни для продажи (core/presence.rs, core/pairs_fresh.rs).
    #[serde(default)]
    pub order_block: Option<String>,
    /// Решение 392 (t180): ценовой коридор лимитного ордера пары (gateway/price_band.rs) — только если биржа его
    /// документирует и отдаёт через API (иначе None, поведение прежнее). Границы сейчас ядро спрашивает у адаптера
    /// контрактом price_band перед покупкой (core/price_band.rs). Box — не растит SpotPairState (стек расчёта).
    #[serde(default)]
    pub price_band: Option<Box<super::price_band::PriceBandRule>>,
    /// Решение 770: валюта пары; ключ состояния в ядре — (тикер, валюта).
    #[serde(default, skip_serializing_if = "Cash::is_base")]
    pub cash: Cash,
}

/// Состояние подключения площадки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    Connected,
    Reconnecting,
    Disconnected,
}

/// Служебное событие шлюза: подключение или ошибка.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GatewayEvent {
    Connection {
        venue: VenueId,
        state: ConnectionState,
        at: DateTime<Utc>,
    },
    Error {
        error: GatewayError,
        at: DateTime<Utc>,
    },
}
