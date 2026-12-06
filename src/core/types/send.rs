//! Файл: core/types/send.rs
//! Что делает: каналы отправки транзакций в сеть (открытая отправка, MEV Guard, билдеры) —
//! описание канала, его состояние и статистика; транзакция в сети и её исход.
//! Кто вызывает: адаптер DEX (создаёт), ядро (газ впустую, учёт), интерфейс (экран «Каналы отправки»).
//! От чего зависит: alloy-primitives, rust_decimal.
//! Настройки: channel.*, send.* (docs/SETTINGS.md); ключи каналов — секреты channel.<id>.key.
//!
//! Решения 33, 41–45: канал — модуль с общим контрактом; способ одиночная/бандл — настройка канала;
//! попадание в блок бот проверяет сам через свой узел; по каналу — отправлено, в блоке, откатов, газ впустую.

use alloy_primitives::B256;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Способ отправки (решение 43).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SendMethod {
    /// Одна транзакция (`eth_sendRawTransaction` или аналог канала).
    Single,
    /// Бандл из одной транзакции без разрешения на откат (`eth_sendBundle` или аналог канала).
    Bundle,
}

impl SendMethod {
    /// Варианты настройки channel.method — в том же порядке, что и способы (стык: каталог настроек
    /// берёт их отсюда, интерфейс сопоставляет способ канала с вариантом через это значение).
    pub const CHOICES: &'static [&'static str] = &["single", "bundle"];

    /// Значение настройки channel.method для способа. Ошибок нет.
    pub const fn setting_value(self) -> &'static str {
        match self {
            SendMethod::Single => Self::CHOICES[0],
            SendMethod::Bundle => Self::CHOICES[1],
        }
    }
}

/// Описание канала — что умеет по официальной документации. Даёт адаптер DEX.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendChannelInfo {
    /// Идентификатор канала — id области настроек «канал» (например «club48»).
    pub id: String,
    /// Название для интерфейса.
    pub title: String,
    /// Какие способы отправки есть у канала по его документации.
    pub methods: Vec<SendMethod>,
    /// Закрытый (приватный) канал; false — открытая отправка в публичный пул.
    pub private: bool,
    /// Есть ли у канала чаевые билдеру по документации.
    pub tips: bool,
    /// Имя секрета ключа канала (secrets::KNOWN); None — ключ не нужен.
    pub secret: Option<String>,
    /// Ссылки на официальную документацию канала.
    pub docs: Vec<String>,
    /// Решение 436 (ревью): канал вида «секвенсор Arbitrum» — минимум цены газа с узла (channel.min_gas_price_gwei не
    /// читается), свои настройки отправки (channel.cond_time_window_s и другие — список в ChannelCard.svelte).
    #[serde(default)]
    pub sequencer: bool,
}

/// Состояние канала сейчас.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ChannelState {
    /// Включён и готов.
    Ready,
    /// Выключен настройкой channel.enabled.
    Disabled,
    /// Нужен ключ, а он не введён (решение 41: канал не используется).
    NoKey,
    /// Не задана нужная настройка — какая именно.
    NotConfigured { reason: String },
    /// Канал отказывает — последняя причина как есть.
    Failing { reason: String },
}

/// Статистика и состояние канала (решение 42). Счётчики — с запуска учёта (хранит адаптер).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendChannelStats {
    pub id: String,
    pub state: ChannelState,
    /// Сколько транзакций (бандлов) канал принял.
    pub sent: u64,
    /// Сколько канал отклонил (ответ-ошибка).
    pub rejected: u64,
    /// Сколько из отправленных попало в блок (по своему узлу), когда транзакцию принял только этот канал.
    pub included: u64,
    /// spec-K К-2: состояние чаевых канала словами («платит», «выкл», «заблокировано: причина»); None — не считалось.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_state: Option<String>,
    /// spec-K К-6: попало в блок, а принимали несколько каналов — засчитывается каждому принявшему (какой билдер
    /// собрал блок, по документации не определить).
    #[serde(default)]
    pub included_shared: u64,
    /// Сколько попало в блок с откатом.
    pub reverted: u64,
    /// Газ, сгоревший на откатах, в нативной монете сети (dex.gas_ticker; BNB на BSC).
    pub gas_wasted_bnb: Decimal,
    /// Отказов по правилам канала подряд (spec-K К-5: nonce, предел блока, прибыль бандла, откат симуляции, размер,
    /// мемпул); обнуляется любым «принят». Канал при этом не Failing.
    #[serde(default)]
    pub rule_rejects_row: u64,
    /// Текст последнего отказа по правилам канала.
    #[serde(default)]
    pub last_rule_reject: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// Исход транзакции в сети (по своему узлу, решение 42).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TxOutcome {
    /// Отправлена, квитанции ещё нет.
    Pending,
    /// В блоке, успех (`status = 0x1`).
    Included,
    /// В блоке, откат (`status = 0x0`) — газ потрачен.
    Reverted,
    /// Не попала в блок за отведённое время (send.max_wait_blocks / deadline) — газ не потрачен.
    NotIncluded,
    /// Nonce занят другой транзакцией, нашей квитанции нет.
    Replaced,
}

/// Транзакция в сети: что отправили, куда, чем кончилось и сколько стоило.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainTx {
    /// Хеш — считается локально до отправки (keccak подписанных байт).
    pub hash: B256,
    pub nonce: u64,
    /// В какие каналы отправлена (id каналов).
    pub channels: Vec<String>,
    pub method: SendMethod,
    pub outcome: TxOutcome,
    /// Номер блока; None — не в блоке.
    pub block: Option<u64>,
    /// `gasUsed` из квитанции.
    pub gas_used: Option<u64>,
    /// `gasUsed × effectiveGasPrice` в нативной монете сети (dex.gas_ticker; BNB на BSC); None — квитанции нет.
    pub gas_bnb: Option<Decimal>,
    /// Чаевые билдеру в нативной монете сети (dex.gas_ticker; BNB на BSC) (если были).
    pub tip_bnb: Option<Decimal>,
    /// Отмена (0 BNB себе с тем же nonce), занявшая nonce вместо этой транзакции; None — отмены не было.
    #[serde(default)]
    pub cancel_hash: Option<B256>,
    /// Газ отмены в нативной монете сети (dex.gas_ticker; BNB на BSC) — потрачен; отдельно от газа самой транзакции (gas_bnb). None — отмены не было.
    #[serde(default)]
    pub cancel_gas_bnb: Option<Decimal>,
    /// Решение 236, дополнение (техлид 09.11): газ разрешений (approve), отправленных в блок перед этой транзакцией
    /// обмена, нативная монета сети (BNB на BSC) (сумма их квитанций). Ставит адаптер DEX у успешного обмена (у ошибки — GatewayError::approve_gas_bnb);
    /// ядро берёт его в затраты сделки (core/deal_gas.rs). None — разрешений не было. Старые записи — None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve_gas_bnb: Option<Decimal>,
    /// Решение 236, дополнение п. 6 (техлид 09.11 по поручению Тиграна): хеш отдельной транзакции перевода чаевых
    /// каналу (nonce + 1 в том же бандле, venues/bsc_dex/exec/txs.rs). Нужен позднему выяснению — прочитать её
    /// квитанцию. None — чаевых не было. Старые записи — None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_hash: Option<B256>,
    /// Газ транзакции перевода чаевых, нативная монета сети (BNB на BSC) (`gasUsed × effectiveGasPrice` её квитанции) — ставит адаптер DEX, когда
    /// чаевые в блоке (tip_bnb есть); ядро берёт его в затраты сделки (core/deal_gas.rs). None — чаевых не было или
    /// квитанция не прочитана (журнал адаптера). Старые записи — None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_gas_bnb: Option<Decimal>,
}

/// Состояние очереди транзакций кошелька DEX (решение 45): одна транзакция за раз, до занятия её nonce в блоке.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WalletQueueState {
    /// Свободна.
    Free,
    /// Ждёт итога транзакции.
    Busy {
        nonce: u64,
        hash: B256,
        since: DateTime<Utc>,
    },
    /// Остановлена до ручной проверки: исход транзакции неизвестен (лимиты отмены, время ожидания, узел недоступен).
    /// Отправки DEX не идут, пока человек не снимет очередь («Снять очередь после ручной проверки»).
    Halted {
        reason: String,
        nonce: Option<u64>,
        hash: Option<B256>,
        since: DateTime<Utc>,
    },
}

/// Решение 497 (W1, Р16.3): итог асинхронной записи состояния кошелька DEX (venues/bsc_dex/wallet/persist.rs) —
/// ядру для тревоги и ворот новых входов (wallet.persist_errors_max). Шлётся на каждой ошибке записи и на первой удаче
/// после серии ошибок. В SQLite не пишется.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalletPersist {
    pub venue: super::market::VenueId,
    /// Кошелёк (счёт DEX); None — без счёта.
    pub account: Option<super::account::DexAccountId>,
    /// Ключ очереди кошелька (строка wallet_queue).
    pub key: String,
    /// true — запись снова удалась (серия кончилась).
    pub ok: bool,
    /// Причина по коду SQLite: «нет места на диске», «база занята», «нет прав на файл», «диск или файл повреждён»,
    /// «другое»; None — при ok.
    pub reason: Option<String>,
    /// Текст ошибки SQLite (при ok — пусто).
    pub text: String,
    /// Ошибок подряд: при ошибке — номер в серии; при ok — длина закончившейся серии.
    pub streak: u64,
}

/// Очередь кошелька площадки DEX — для экрана и уведомлений.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalletQueue {
    pub venue: super::market::VenueId,
    /// Решение 132: чья очередь — id счёта (кошелька) DEX; у каждого кошелька своя очередь. None — до решения 132.
    #[serde(default)]
    pub account: Option<super::account::DexAccountId>,
    pub state: WalletQueueState,
    /// Только у остановленной очереди с известным nonce: занят ли он уже в блоке (nonce кошелька на «latest»).
    /// false — висящая транзакция ещё может пройти позже: снятие — только с отдельным подтверждением.
    /// None — не остановлена, nonce неизвестен или узел не ответил.
    #[serde(default)]
    pub nonce_taken: Option<bool>,
    /// Решение 408 (ответ Тиграна 9б): пометка смены состояния для уведомления — «снята автоматически: транзакция 0x…
    /// вошла в блок N» (venues/bsc_dex/wallet/auto_release.rs). None — без пометки (ручное снятие, обычные события).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Решение 496: очередь занята (Busy), срок первой отмены вышел, а nonce ещё не занят — идёт платная отмена.
    /// Ставит трекер адаптера (venues/bsc_dex/send/track.rs, только модель газа legacy без окна «выброшена» — BSC);
    /// любое следующее событие очереди (свободна, остановлена, новая транзакция) идёт без флага. Читают только ворота
    /// новых входов ядра (core/wallet_queue_gate.rs). В SQLite не пишется; старые события без поля — false.
    #[serde(default)]
    pub overdue: bool,
    /// Решение 497 (E1): транзакция nonce не входит — данные алерта застревания (core/types/send_stall.rs). Шлётся при
    /// первой платной попытке, каждой новой подписанной, Halted с этой причиной. None — не застревание.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall: Option<Box<super::send_stall::Stall>>,
    /// Решение 497 (E1): событие Free после события со stall — чем разрешилось. None — иначе.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Box<super::send_stall::Resolved>>,
}
