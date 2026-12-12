//! Файл: core/types/control.rs
//! Что делает: статистика газа по монете (решение 36), застрявшие монеты и ручное управление
//! (решение 37), команды человека из интерфейса и Telegram (решение 157: и команды плашки режима).
//! Кто вызывает: ядро (ведёт), интерфейс (экраны «Статистика газа», «Ручное управление»),
//! уведомления (кнопки Telegram превращаются в команды).
//! От чего зависит: core/types/market.rs, rust_decimal.
//! Настройки: stuck.* (режим и пороги), coin.blocked* (ручной чёрный список).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::market::{Asset, VenueId};

/// Статистика газа по монете (решение 36). Сгоревший газ в расчёт сделки не входит — только сюда.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoinGasStats {
    pub asset: Asset,
    /// Сколько обменов отправлено.
    pub attempts: u64,
    /// Сколько прошло успешно.
    pub successes: u64,
    /// Сколько отменено (откат, не попала в блок, отменено правилом шлюза).
    pub cancels: u64,
    /// Газ на неудачных обменах, BNB.
    pub gas_wasted_bnb: Decimal,
    /// Газ всего, BNB.
    pub gas_total_bnb: Decimal,
    /// Итог по монете: прибыль минус убыток сделок минус газ впустую, USDT.
    pub result_usdt: Decimal,
    pub updated_at: DateTime<Utc>,
}

/// Монета дошла, а продавать невыгодно, и убыток больше stuck.max_loss_pct — ждём решения человека
/// (режим «Порог убытка», решение 37). Алерт в Telegram с кнопками «Продать сейчас» и «Беру на себя».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StuckAlert {
    /// Идентификатор алерта — UUID (36 знаков): его несут кнопки Telegram (callback_data ≤ 64 байт) и интерфейса.
    pub id: String,
    pub deal_id: String,
    pub venue: VenueId,
    pub asset: Asset,
    pub qty: Decimal,
    /// Убыток при продаже по рынку сейчас, %; None — котировки продажи нет (решение 100: продажа не прошла).
    pub loss_pct: Option<Decimal>,
    /// Тот же снимок продажи, убыток в USDT до округления процента. Старые записи хранят только процент.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_usdt: Option<Decimal>,
    /// Почему ждём человека: «убыток выше порога» или «продажа не прошла: …» (решение 100).
    #[serde(default)]
    pub reason: Option<String>,
    pub at: DateTime<Utc>,
    /// Решение 177: отказ продажи, из-за которого алерт (текст ошибки площадки); None — алерт по убытку. По нему
    /// повторный ОДИНАКОВЫЙ отказ (числа не в счёт) обновляет эту запись, а не ставит новый алерт (core/manual_repeat.rs).
    #[serde(default)]
    pub error: Option<String>,
    /// Решение 177: сколько раз подряд продажа по этой записи не прошла с тем же отказом (0 — запись до решения 177).
    #[serde(default)]
    pub attempts: u32,
    /// Решение 408 (t193): сделки, которым по учёту принадлежат монеты на счёте этой сделки («своих монет не видно»,
    /// core/remain_fact.rs all_foreign) — кнопки «Открыть сделку <ID>» у записи в Telegram. Пусто — у прочих алертов.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<String>,
    /// Не подтверждён доступный остаток после отказа вывода.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_recovery: Option<BalanceRecovery>,
}

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct BalanceRecovery {
    pub announced: bool,
    pub funding_move_started: bool,
}

impl<'de> Deserialize<'de> for BalanceRecovery {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Current { announced: bool, funding_move_started: bool },
            PreviouslyVisible(bool),
        }
        let (announced, funding_move_started) = match Stored::deserialize(de)? {
            Stored::Current { announced, funding_move_started } => (announced, funding_move_started),
            Stored::PreviouslyVisible(funding_move_started) => (true, funding_move_started),
        };
        Ok(Self { announced, funding_move_started })
    }
}

impl BalanceRecovery {
    pub(crate) fn announce(&mut self) -> bool {
        if self.announced {
            return false;
        }
        self.announced = true;
        true
    }
}

impl StuckAlert {
    pub fn visible(&self) -> bool {
        self.balance_recovery.is_none_or(|state| state.announced)
    }
}

/// Монеты, которые человек забрал себе («Беру на себя»): списаны из учёта бота, бот работает дальше.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualHolding {
    pub id: String,
    pub deal_id: String,
    pub venue: VenueId,
    pub asset: Asset,
    /// Сколько монет было на момент «Беру на себя».
    pub qty: Decimal,
    /// Причина (из алерта или введённая человеком).
    pub reason: String,
    pub taken_at: DateTime<Utc>,
}

/// Откуда пришла команда.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandSource {
    /// Интерфейс.
    Ui,
    /// Кнопка Telegram — только из настроенного чата notify.telegram_chat (решение 37).
    Telegram { chat: String },
}

/// Команда человека ядру.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManualAction {
    /// «Продать сейчас» по алерту.
    SellNow { alert_id: String },
    /// Сверить остаток и либо запустить обычную продажу, либо вернуть обычную карточку.
    CheckWithdrawalBalance { alert_id: String, auto: bool },
    /// «Беру на себя» по алерту.
    TakeOver { alert_id: String },
    /// «Вернуть боту» — возврат по реальному балансу площадки.
    ReturnToBot { holding_id: String },
    /// «Продать сейчас» для остановленной сделки (Halted) — по реальному балансу площадки (решение 100).
    SellHalted { deal_id: String },
    /// «Продать и перегнать» по алерту: продажа по рынку, затем выручка USDT — на площадку покупки (решение 101).
    SellNowReturn { alert_id: String },
    /// «Продать и перегнать» для остановленной сделки (решение 101).
    SellHaltedReturn { deal_id: String },
    /// One of the two choices in a Telegram quote. The core owns the actual destination.
    QuotedSale {
        record: String,
        quote_id: String,
        away: bool,
    },
    /// «Продано вручную»: человек продал сам; usdt — полученная выручка в монете площадки (venue.quote_asset; имя поля —
    /// прежнее), строка-число — сделка закрывается фактом.
    SoldManually { deal_id: String, usdt: String },
    /// Решение владельца 30.11.2026 (T-SETTLE-IOC): «Сконвертировано вручную» — конверсия круга USDC → USDT не прошла,
    /// человек сконвертировал остаток сам; usdt — сколько USDT получено (строка-число), сделка закрывается этой суммой.
    ConvertedManually { deal_id: String, usdt: String },
    /// «Оставить как USDC» — сделка закрывается, остаток USDC остаётся на бирже, в итог — по курсу учёта (ledger_rate).
    KeepUsdc { deal_id: String },
    /// «Конвертировать по рынку» — конверсия остатка USDC → USDT без нашего лимита, итог — по факту.
    ConvertMarket { deal_id: String },
    /// Решение 163: «Перегнать» — ещё одна попытка возврата выручки закрытой сделки («выручка не вернулась»).
    UsdtRetry { deal_id: String },
    /// Решение 163: «Перегнано вручную» — человек перевёл выручку сам; запись закрывается, возврат — «вручную».
    /// Решение 236, дополнение п. 2 (техлид 09.11): usdt — сколько зачислено на площадке покупки в монете части (ответ человека
    /// числом, как в «Продано вручную»); None или «-» — человек не знает: затраты возврата в итог не входят, пометка.
    UsdtReturnedManually {
        deal_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usdt: Option<String>,
    },
    /// Решение 157: плашка режима (ControlBar) из Telegram — «Старт» / «Пауза» / «Стоп» (Core::set_mode_by).
    SetMode { mode: crate::core::risk::Mode },
    /// Решение 157: «Снять паузу» площадки (как POST /api/control/venue/{id}/resume).
    ResumeVenue { venue: String },
    /// Решение 230: «Снять паузу» кошелька DEX (как POST /api/control/wallet/{id}/resume); wallet — id (w1…w7).
    ResumeWallet { wallet: String },
    /// Решение 157: «Снять карантин» монеты (как POST /api/control/quarantine/{id}/release); id — адрес или тикер.
    ReleaseQuarantine { id: String },
    /// Решение 157: «Сбросить лимит дня» (решение 153, как POST /api/control/daily-limit/reset) — общий: вся система
    /// и все площадки (решение 173).
    ResetDailyLimit,
    /// Решение 173: «Сбросить лимит дня» одной площадки (как POST /api/control/venue/{id}/daily-limit/reset).
    ResetVenueLimit { venue: String },
    /// Решение 174: «Продать» в панели «Балансы» — всё свободное количество монеты `asset` со счёта `account` биржи
    /// `venue` по рынку в котируемую монету (venue.quote_asset); не на торговом счёте — сначала перевод на него.
    SellBalance {
        venue: String,
        account: String,
        asset: String,
    },
    /// Решение 405 (ответ Тиграна на ревью Н3): «Отменить ожидание» ручного действия, ждущего окончания идущих сделок
    /// монеты (core/manual_wait.rs); id — ID ожидания (GET /api/manual — waits).
    CancelManualWait { id: String },
    /// Решение 176: «Перевести USDT» (котируемую монету площадки, venue.quote_asset) — с площадки `from` (у DEX — кошелёк `from_wallet`) на `to` (`to_wallet`) сумму
    /// `amount` (строка-число) тем же перегоном USDT ядра, что возврат выручки (core/usdt_transfer.rs).
    TransferUsdt {
        from: String,
        from_wallet: Option<String>,
        to: String,
        to_wallet: Option<String>,
        amount: String,
    },
    /// Решение 408 (t193): «Снять очередь кошелька» DEX после ручной проверки (как кнопка экрана «Каналы отправки»,
    /// контракт release_wallet_queue); wallet — id кошелька (решение 132); pending_ok — второе подтверждение: nonce
    /// удержанной транзакции ещё не занят. Интерфейс (POST /api/wallet-queue/…/release) — та же команда.
    ///
    /// Ревью t193 (Н2, М2): nonce и hash — удержанная транзакция, которую человек видел в вопросе; перед снятием всегда
    /// сверяются с текущей остановкой (другая, в том числе с nonce и hash при вопросе без них, — отказ). Интерфейс
    /// (POST /api/wallet-queue/…/release) снимает текущую — идёт мимо команды (core/commands_ext.rs release_queue).
    ReleaseWalletQueue {
        venue: String,
        #[serde(default)]
        wallet: Option<String>,
        #[serde(default)]
        pending_ok: bool,
        #[serde(default)]
        nonce: Option<u64>,
        #[serde(default)]
        hash: Option<String>,
    },
    /// Решение 408 (исключение из решения 157, Тигран 18.11): «Открыть вход монеты» с биржи — биржа убирается из
    /// coin.entry_blocked_venues (последняя — очищаются и список, и coin.entry_blocked_note), как «Открыть» экрана
    /// «Монеты» (WithdrawBlocked.svelte); coin — id области «монета» (адрес 0x… или тикер).
    OpenCoinEntry { coin: String, venue: String },
    /// Решение 408 (исключение из решения 157): «Убрать из чёрного списка» — coin.blocked и coin.blocked_note
    /// очищаются, как «Убрать» экрана «Монеты» (ManualBlacklist.svelte); coin — id области «монета».
    Unblacklist { coin: String },
    /// Решение 408: «Развернуть исполнитель» кошелька — после оценки газа, которую человек видел (sha256 и wnative —
    /// из неё, как POST /api/venues/{id}/executor/deploy). Только по нажатию человека; бот сам не разворачивает.
    ///
    /// Ревью t193 (Н1): executor — адрес исполнителя кошелька v1, который человек видел в вопросе (0x…); перед
    /// отправкой сверяется с текущим (адрес сменился или версия уже не v1 — отказ, повторного развёртывания нет).
    DeployExecutor {
        venue: String,
        wallet: String,
        sha256: String,
        wnative: String,
        #[serde(default)]
        executor: Option<String>,
    },
    /// Решение 497 (spec-T Б): «Купить газ» — купить монету газа площадки DEX `dex` на бирже `cex` на `usdt` (строка-
    /// число) и вывести по BSC на кошелёк `wallet` (core/gas_buy.rs).
    BuyGas { dex: String, wallet: String, cex: String, usdt: String },
    /// Решение 497 (spec-T Б): «Повторить вывод» купленного газа с `cex` на кошелёк `wallet` (без новой покупки).
    RetryGasWithdraw { dex: String, wallet: String, cex: String },
    /// Аудит 4 N1: «Проверено, снять» — человек проверил на бирже покупку или вывод газа с неизвестным исходом
    /// кошелька `wallet`; этап снимается, новая покупка и повтор вывода снова возможны.
    GasBuyChecked { wallet: String },
    /// Решение 497 (M1, Р13.12, Р16.1): [Да] на вопрос «Продать?» при газе выше потолка; nonce None — первый вопрос
    /// (итог команды продажи), Some — повторный (продажа не вошла за срок, трекер держит nonce). Срок
    /// notify.dialog_ttl_s на него не действует (Р18.1) — защиту даёт ядро: исполняется, только пока вопрос жив.
    GasConfirm {
        deal: String,
        #[serde(default)]
        nonce: Option<u64>,
    },
    /// Решение 518: «Проверить снова и продолжить» — поиск внутреннего перевода с неизвестным исходом в истории биржи в
    /// окне [t0, момент нажатия]; найден — шаг книги подтверждён, процесс продолжается с шага. key — id записи книги.
    FundCheck { key: String },
    /// Решение 518: «Сверено: деньги на счёте вывода» (withdraw_acc = true — запись OnWithdrawAcc, «Перегнать» делает
    /// только вывод) или «Сверено: деньги на торговом» (запись снимается, «Перегнать» — прежним путём).
    FundReconciled { key: String, withdraw_acc: bool },
    /// Решение 497 (M1): [Нет] на вопрос «Продать?» — потолок сохранён, сделка в прежнем меню.
    GasConfirmNo {
        deal: String,
        #[serde(default)]
        nonce: Option<u64>,
    },
    /// Решение 521: «Лучшая цена» после ответа «Коридор цены биржи» — только чтение (core/sell_band_cmd.rs); key — id
    /// сделки или «bal:<биржа>:<счёт>:<монета>».
    SellBandBest { key: String },
    /// Решение 521: «Продать по рынку» — показ % убытка по свежему стакану и коридору; ордера нет.
    SellBandMarket { key: String },
    /// Решение 521: «Да, продать по рынку» — подтверждение показанного убытка; ордер — только здесь.
    SellBandConfirm { key: String },
}

impl ManualAction {
    /// Надпись кнопки действия — как на экранах «Ручное управление» и плашке режима (для журнала и Telegram).
    /// Принимает: действие. Возвращает: надпись. Ошибок нет.
    pub fn title(&self) -> &'static str {
        use crate::core::risk::Mode;
        match self {
            Self::SellNow { .. } | Self::SellHalted { .. } => "Продать сейчас",
            Self::CheckWithdrawalBalance { auto: true, .. } => "Проверить и продать автоматически",
            Self::CheckWithdrawalBalance { auto: false, .. } => "Проверить ещё раз (вручную)",
            Self::SellNowReturn { .. } | Self::SellHaltedReturn { .. } => "Продать и перегнать",
            Self::QuotedSale { away: true, .. } => "Перегнать и продать",
            Self::QuotedSale { away: false, .. } => "Продать на текущем месте",
            Self::TakeOver { .. } => "Беру на себя",
            Self::ReturnToBot { .. } => "Вернуть боту",
            Self::SoldManually { .. } => "Продано вручную",
            Self::UsdtRetry { .. } => "Перегнать",
            Self::UsdtReturnedManually { .. } => "Перегнано вручную",
            Self::ConvertedManually { .. } => "Сконвертировано вручную",
            Self::KeepUsdc { .. } => "Оставить как USDC",
            Self::ConvertMarket { .. } => "Конвертировать по рынку",
            Self::SetMode {
                mode: Mode::Running,
            } => "Старт",
            Self::SetMode { mode: Mode::Paused } => "Пауза",
            Self::SetMode {
                mode: Mode::Stopped,
            } => "Стоп",
            Self::ResumeVenue { .. } | Self::ResumeWallet { .. } => "Снять паузу",
            Self::ReleaseQuarantine { .. } => "Снять карантин",
            Self::ResetDailyLimit => "Сбросить лимит дня",
            Self::ResetVenueLimit { .. } => "Сбросить лимит дня площадки",
            Self::SellBalance { .. } => "Продать",
            Self::TransferUsdt { .. } => "Перевести USDT",
            Self::CancelManualWait { .. } => "Отменить ожидание",
            Self::FundCheck { .. } => "Проверить снова и продолжить",
            Self::FundReconciled { withdraw_acc: true, .. } => "Сверено: деньги на счёте вывода",
            Self::FundReconciled { withdraw_acc: false, .. } => "Сверено: деньги на торговом",
            Self::ReleaseWalletQueue { .. } => "Снять очередь кошелька",
            Self::OpenCoinEntry { .. } => "Открыть вход монеты",
            Self::Unblacklist { .. } => "Убрать из чёрного списка",
            Self::DeployExecutor { .. } => "Развернуть исполнитель",
            Self::BuyGas { .. } => "Купить газ",
            Self::RetryGasWithdraw { .. } => "Повторить вывод газа",
            Self::GasBuyChecked { .. } => "Проверено, снять",
            Self::GasConfirm { .. } => "Да, продать",
            Self::GasConfirmNo { .. } => "Нет",
            Self::SellBandBest { .. } => "Лучшая цена",
            Self::SellBandMarket { .. } => "Продать по рынку",
            Self::SellBandConfirm { .. } => "Да, продать по рынку",
        }
    }
}

/// Команда с источником — для журнала.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualCommand {
    pub action: ManualAction,
    pub source: CommandSource,
    /// Кто нажал: у Telegram — пользователь (id и @username, как его описал notify); у интерфейса — None
    /// (авторизации веб-сервера пока нет). Для журнала.
    #[serde(default)]
    pub by: Option<String>,
    pub at: DateTime<Utc>,
}
