//! Файл: core/types/manual_feed.rs
//! Что делает: запись экрана «Ручное управление» вместе с её кнопками (решение 156) — один источник и для экрана
//! (GET /api/manual, поле records), и для Telegram (notify/mirror*.rs): те же кнопки, те же команды ядра
//! (ManualAction), те же вопросы подтверждения и та же недоступность (disabled) с причиной.
//! Кто вызывает: core/manual_feed.rs (собирает), api/control.rs (экран), notify (Telegram).
//! От чего зависит: core/types/control.rs (ManualAction), serde.
//! Настройки: нет.

use serde::{Deserialize, Serialize};

use super::control::ManualAction;

/// Вид записи — таблица экрана «Ручное управление».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordKind {
    /// «Застрявшие монеты — ждут решения» (StuckAlert, решение 37).
    Alert,
    /// «Монеты «Беру на себя»» (ManualHolding).
    Holding,
    /// «Остановленные сделки — ждут разбора» (Deal в шаге Halted, решение 100).
    Halted,
    /// «Выручка не вернулась — ждёт перегона» (аудит Base/Ethereum: монета — в тексте записи, venue.quote_asset; закрытая сделка, Deal.usdt_return = NotReturned, решение 163).
    UsdtReturn,
    /// Решение 577: «Деньги сделки: итог внутреннего перевода или вывода неизвестен» — запись книги денег сделки
    /// (gateway/fund_book.rs, шаг Unknown), кнопки «Проверить снова и продолжить» и «Сверено: …».
    FundStep,
    /// Решение 588: частичная покупка ждёт разбора другой сделки (manual_own/partial_wait.rs) — «Продать на бирже сейчас»,
    /// «Беру на себя».
    PartialWait,
    /// Решение 611: перевод USDT вне сделки с неизвестным исходом (cash_transfer/record.rs) — «Проверено, снять».
    UsdtMove,
    /// Решение 621: перевод монет сделки дольше нормы (manual_own/stop_row.rs) — «Прекратить ожидание».
    TransferWait,
    /// Решение 770: обмен выручки — исход ордера неизвестен (cash_swap/hand.rs) — «Обмена не было — обменять».
    CashSwap,
}

impl RecordKind {
    /// Буква вида в ключе записи («a», «h», «d») — короткая, чтобы ключ влез в callback_data (≤ 64 байт).
    pub fn letter(self) -> char {
        match self {
            Self::Alert => 'a',
            Self::Holding => 'h',
            Self::Halted => 'd',
            Self::UsdtReturn => 'u',
            Self::FundStep => 'f',
            Self::PartialWait => 'p',
            Self::UsdtMove => 'm',
            Self::TransferWait => 'w',
            Self::CashSwap => 's',
        }
    }

    /// Заголовок таблицы экрана.
    pub fn title(self) -> &'static str {
        match self {
            Self::Alert => "Застрявшая монета — ждёт решения",
            Self::Holding => "Монеты «Беру на себя»",
            Self::Halted => "Остановленная сделка — ждёт разбора",
            Self::UsdtReturn => "Выручка не вернулась — ждёт перегона",
            Self::FundStep => "Деньги сделки — итог перевода неизвестен",
            Self::PartialWait => "Частичная покупка — ждёт разбора другой сделки",
            Self::UsdtMove => "Перевод USDT — исход неизвестен",
            Self::TransferWait => "Перевод сделки идёт дольше нормы",
            Self::CashSwap => "Обмен выручки — исход неизвестен",
        }
    }
}

/// Кнопка записи — ровно та, что на экране.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualButton {
    /// Код кнопки внутри записи (sell_now, sell_ret, take_over, sold_man, return_bot, usdt_retry, usdt_manual) — уходит
    /// в callback_data. Кнопки старых сообщений, которых больше нет у записи (например conv_man, keep_usdc, conv_mkt
    /// удалённой конверсии денежного круга), — ответ «Неизвестная кнопка» или «Уже выполнено» (notify/press_record.rs).
    pub code: String,
    /// Надпись (как на экране).
    pub title: String,
    /// Команда ядру — та же, что шлёт экран в POST /api/manual/command. Если input задан — поле usdt
    /// у SoldManually / UsdtReturnedManually заполняет человек (экран — prompt, Telegram — ответ на сообщение ForceReply).
    pub action: ManualAction,
    /// Вопрос подтверждения (экран — confirm, Telegram — вторая кнопка «Да, …»). «{usdt}» заменяется введённой суммой.
    pub confirm: String,
    /// Нужен ввод: вопрос «Сколько <монета площадки> вы получили…» (venue.quote_asset). None — без ввода.
    pub input: Option<String>,
    /// Кнопка недоступна — причина (экран — disabled с подсказкой, Telegram — кнопки нет, причина в тексте).
    pub disabled: Option<String>,
    /// Второстепенная кнопка (вид на экране, class="quiet").
    pub quiet: bool,
    /// Решение 611: второе подтверждение — после «Да» на confirm (экран — ещё один confirm, Telegram — ещё один вопрос).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<SecondAsk>,
}

/// Второе подтверждение кнопки: вопрос и команда (без него ядро первую команду отклоняет).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondAsk {
    pub question: String,
    pub action: ManualAction,
}

impl ManualButton {
    /// Команда с введённой суммой (для SoldManually; решение 236, дополнение п. 2 — и UsdtReturnedManually: сколько
    /// зачислено), иначе — как есть. Принимает: сумму (None — ввода нет).
    pub fn action_with(&self, usdt: Option<&str>) -> ManualAction {
        match (&self.action, usdt) {
            (ManualAction::SoldManually { deal_id, at, cur, .. }, Some(u)) => ManualAction::SoldManually {
                deal_id: deal_id.clone(),
                usdt: u.trim().to_string(),
                at: at.clone(),
                cur: cur.clone(),
            },
            (ManualAction::UsdtReturnedManually { deal_id, .. }, Some(u)) => {
                ManualAction::UsdtReturnedManually {
                    deal_id: deal_id.clone(),
                    usdt: Some(u.trim().to_string()),
                }
            }
            (a, _) => a.clone(),
        }
    }

    /// Вопрос подтверждения с суммой. Принимает: сумму (None — без замены).
    pub fn confirm_with(&self, usdt: Option<&str>) -> String {
        match usdt {
            Some(u) => self.confirm.replace("{usdt}", u.trim()),
            None => self.confirm.clone(),
        }
    }
}

/// Запись экрана с кнопками.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualRecord {
    /// Ключ записи «<буква вида>.<id>» (id алерта, записи «Беру на себя» или сделки).
    pub key: String,
    pub kind: RecordKind,
    /// id объекта: алерта, записи «Беру на себя» или сделки (для Halted и UsdtReturn).
    pub object_id: String,
    /// Сделка записи.
    pub deal_id: String,
    /// Площадка, где монеты (фильтр notify.event.venues).
    pub venue: String,
    /// Текст записи — те же поля, что в строке таблицы экрана (решение 164: со своим заголовком и значком,
    /// числа округлены, причина человеческими словами).
    pub text: String,
    /// Решение 164: причина коротко, по-человечески — колонка «Причина» экрана.
    #[serde(default)]
    pub reason: String,
    /// Решение 164: полный исходный текст причины — по наведению на экране.
    #[serde(default)]
    pub reason_full: String,
    pub buttons: Vec<ManualButton>,
    /// Решение 408 (t193): сделки-держатели монет («своих монет не видно», StuckAlert.holders) — кнопки «Открыть
    /// сделку <ID>» в Telegram (notify/mirror_view.rs). Пусто — у прочих записей.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<String>,
}

impl ManualRecord {
    /// Ключ записи. Принимает: вид, id объекта. Возвращает: «a.<id>» и т.п.
    pub fn key_of(kind: RecordKind, object_id: &str) -> String {
        format!("{}.{object_id}", kind.letter())
    }

    /// Относится ли команда к этой записи (для итога «выполнено: кто, что, итог»).
    /// Принимает: команду. Возвращает: true — команда этой записи. Ошибок нет.
    pub fn matches(&self, a: &ManualAction) -> bool {
        use ManualAction as M;
        match (self.kind, a) {
            (RecordKind::Alert | RecordKind::Halted, M::QuotedSale { record, .. }) => {
                record == &self.key
            }
            (
                RecordKind::Alert,
                M::SellNow { alert_id, .. }
                    | M::SellNowReturn { alert_id, .. }
                    | M::TakeOver { alert_id }
                    | M::CheckWithdrawalBalance { alert_id },
            ) => alert_id == &self.object_id,
            (RecordKind::Holding, M::ReturnToBot { holding_id }) => holding_id == &self.object_id,
            (RecordKind::Halted, M::SellHalted { deal_id, .. } | M::SellHaltedReturn { deal_id, .. }) => deal_id == &self.object_id,
            (
                RecordKind::UsdtReturn,
                M::UsdtRetry { deal_id, .. } | M::UsdtReturnedManually { deal_id, .. },
            ) => deal_id == &self.object_id,
            (RecordKind::FundStep, M::FundCheck { key } | M::FundReconciled { key, .. }) => key == &self.object_id,
            (RecordKind::PartialWait, M::PartialSell { deal_id } | M::PartialTake { deal_id }) => deal_id == &self.object_id,
            (RecordKind::TransferWait, M::StopTransferWait { deal_id, .. }) => deal_id == &self.object_id,
            (RecordKind::CashSwap, M::CashSwap { deal_id, .. }) => deal_id == &self.object_id,
            (RecordKind::UsdtMove, M::UsdtMoveChecked { id }) => id == &self.object_id,
            (_, M::SoldManually { deal_id, .. }) => deal_id == &self.deal_id,
            _ => false,
        }
    }

    /// Второе подтверждение кнопки с этой командой (решение 611). Возвращает: вопрос и команду или None.
    pub fn second(&self, a: &ManualAction) -> Option<SecondAsk> {
        self.buttons.iter().find(|b| b.action == *a)?.second.clone()
    }

    /// Кнопка записи по коду. Возвращает: кнопку или None.
    pub fn button(&self, code: &str) -> Option<&ManualButton> {
        self.buttons.iter().find(|b| b.code == code)
    }
}
