//! Файл: venues/bsc_dex/send/reject_kind.rs
//! Что делает: делит отказы каналов отправки на два класса (spec-K-v8 К-5, решение 497):
//! «отклонил по своим правилам» (билдер ответил осмысленной ошибкой JSON-RPC: nonce, предел блока, прибыль бандла,
//! откат симуляции, размер бандла, «из мемпула») и «сломан» (транспорт, HTTP, формат ответа). Первый класс не делает
//! канал Failing — канал жив, просто не взял этот бандл; второй — делает, как раньше.
//! Перечень — тексты ЗАПИСАННЫХ ответов каналов (crash1/journal.jsonl 04.12.2026, crash2/journal_before.jsonl), это
//! не настройка и не порог: новый текст отказа без записи сюда не попадает и считается поломкой (безопасная сторона —
//! канал виден как Failing).
//! Кто вызывает: send/mod.rs classify.
//! От чего зависит: ничего.
//! Настройки: нет.

/// Признаки ответа «отклонил по правилам» и короткое имя класса для экрана «Каналы».
/// Источник каждой строки — записанный ответ канала (id журнала в комментарии).
const RULE_TEXTS: &[(&str, &str)] = &[
    // NodeReal -32000, crash1 id 26444957, 26445064: состояние билдера отстаёт от нашего узла.
    ("nonce too high", "nonce впереди состояния билдера"),
    // NodeReal -32000, crash1 id 26366481: nonce уже занят в блоке.
    ("nonce too low", "nonce уже занят"),
    // NodeReal -38000, crash2 id 24605533: голова билдера отстала от нашей.
    (
        "maxblocknumber should not be",
        "предел блока бандла вне окна билдера",
    ),
    // NodeReal -32000, crash2 id 23485467.
    (
        "bundle total profit is too low",
        "прибыль бандла мала для билдера",
    ),
    // NodeReal -32000, crash1 id 26442667: симуляция бандла без revertingTxHashes откатилась.
    ("non-reverting tx in bundle failed", "бандл откатился бы"),
    // BlockRazor RPC -32000, crash1 id 26400626: симуляция транзакции откатилась.
    ("transaction execution failed", "транзакция откатилась бы"),
    // 48 Club -48048, crash1 id 26403523: предел числа tx уровня 48SoulPoint.
    ("bundle too large", "бандл длиннее предела канала"),
    // JetBuilder -38000, crash1 id 26374276.
    (
        "all txs in the bundle are from mempool",
        "все tx бандла уже в мемпуле",
    ),
];

/// Класс отказа канала.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectKind {
    /// Канал ответил осмысленным отказом по своим правилам; строка — имя класса.
    Rule(&'static str),
    /// Сбой транспорта, HTTP или формата — канал помечается Failing.
    Broken,
}

/// Класс отказа по тексту ошибки канала. Принимает: текст ошибки (GatewayError.message). Возвращает: Rule с именем
/// класса, если текст содержит записанный признак (без учёта регистра), иначе Broken. Ошибок нет.
pub fn kind(message: &str) -> RejectKind {
    let low = message.to_ascii_lowercase();
    RULE_TEXTS
        .iter()
        .find(|(needle, _)| low.contains(needle))
        .map(|(_, name)| RejectKind::Rule(name))
        .unwrap_or(RejectKind::Broken)
}

#[cfg(test)]
#[path = "reject_kind_tests.rs"]
mod tests;

/// spec-K К-7: ответ «эта транзакция уже есть в канале» — не принято, но и не «нет нигде» (повторная подача той же
/// отмены): «all txs in the bundle are from mempool» (JetBuilder, запись журнала id 26374276) и «insufficient gasprice
/// increasement» (48 Club F.A.Q.: подача того же отправителя считается попыткой замены). Принимает: текст ответа.
/// Ошибок нет.
pub fn already_in_channel(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("all txs in the bundle are from mempool")
        || m.contains("insufficient gasprice increasement")
}
