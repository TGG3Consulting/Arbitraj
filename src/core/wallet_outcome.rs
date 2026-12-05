//! Файл: core/wallet_outcome.rs
//! Что делает: решение 496 (меняет решения 64 и 231) — учёт открытых «исход неизвестен» по КОШЕЛЬКУ площадки DEX
//! (чистая логика над Risk, без ядра; образец — outcome_open.rs, там учёт по площадке). Неясный исход транзакции
//! кошелька ставит на паузу только этот кошелёк: новые сделки им не начинаются (risk::can_open), он не цель перегона;
//! остальные кошельки и биржи торгуют. Запись хранится отдельно от паузы сверки (Risk.wallet_paused) — ни одна не
//! перезаписывает другую; в снимке для интерфейса запись «исход неизвестен» показывается поверх сверки (risk::snapshot).
//! У записи три основания, она снимается, когда не осталось ни одного:
//! - resolving — ключи операций, исход которых бот выясняет сам (outcome_resolve.rs);
//! - manual — есть операция «только человек» (без ключа или не выясненная за срок);
//! - await_queue — операция без опроса (разрешение заранее): исход установит адаптер, пауза снимается событием очереди
//!   кошелька «свободна» (queue_notify.rs) — в том числе после ручного снятия очереди.
//!
//! «Снять паузу» кошелька человеком снимает запись целиком (wallet_pause.rs resume_wallet). Только память: после
//! перезапуска записей нет (как у учёта по площадке).
//! Кто вызывает: rules_stop_wallet.rs (put), outcome_resolve.rs (resolving, resolved, unresolved), queue_notify.rs
//! (queue_free), risk.rs (can_open, snapshot), wallet_pause.rs.
//! От чего зависит: risk.rs (Risk), wallet_pause.rs (WalletPause), outcome_open.rs (Lift).
//! Настройки: нет.

use std::collections::BTreeSet;

use super::outcome_open::Lift;
use super::risk::Risk;
use super::wallet_pause::WalletPause;

/// Открытые «исход неизвестен» одного кошелька на площадке DEX.
#[derive(Debug, Clone, PartialEq)]
pub struct WalletOpen {
    /// Что показать человеку и чем отказать новой сделке.
    pub pause: WalletPause,
    /// Ключи операций, исход которых бот выясняет сам.
    pub resolving: BTreeSet<String>,
    /// Есть операция, исход которой выясняет только человек.
    pub manual: bool,
    /// Есть операция без опроса: ждём событие очереди кошелька «свободна».
    pub await_queue: bool,
}

/// Как учитывать новую операцию с неясным исходом.
#[derive(Debug, Clone, Copy)]
pub enum How<'a> {
    /// Исход выясняет задача операции: ключ «чем найти» (None или пусто — только человек).
    Polled(Option<&'a str>),
    /// Опрашивать некому — ждём событие очереди кошелька «свободна».
    AwaitQueue,
}

/// Что делает: новая операция «исход неизвестен» кошелька. Принимает: состояние риска, ключ паузы кошелька
/// (wallet_pause::key), паузу для показа (берётся только у новой записи), как учитывать. Возвращает: true — записи не
/// было (пауза новая). Ошибок нет.
pub fn put(r: &mut Risk, wallet: &str, pause: WalletPause, how: How<'_>) -> bool {
    let fresh = !r.wallet_outcome.contains_key(wallet);
    let o = r
        .wallet_outcome
        .entry(wallet.to_string())
        .or_insert_with(|| WalletOpen {
            pause,
            resolving: BTreeSet::new(),
            manual: false,
            await_queue: false,
        });
    match how {
        How::Polled(Some(k)) if !k.is_empty() => {
            o.resolving.insert(k.to_string());
        }
        How::Polled(_) => o.manual = true,
        How::AwaitQueue => o.await_queue = true,
    }
    fresh
}

/// Ключ кошелька, у которого выясняется операция с этим ключом. Ошибок нет.
fn holder(r: &Risk, op: &str) -> Option<String> {
    r.wallet_outcome
        .iter()
        .find(|(_, o)| o.resolving.contains(op))
        .map(|(k, _)| k.clone())
}

/// Снимает запись, если оснований не осталось. Возвращает: Lift. Ошибок нет.
fn settle(r: &mut Risk, wallet: &str) -> Lift {
    let Some(o) = r.wallet_outcome.get(wallet) else {
        return Lift::Gone;
    };
    if !o.resolving.is_empty() || o.manual || o.await_queue {
        return Lift::Kept {
            left: o.resolving.len(),
            manual: o.manual || o.await_queue,
        };
    }
    r.wallet_outcome.remove(wallet);
    Lift::Lifted
}

/// Выясняет ли бот исход операции с этим ключом по учёту кошельков (человек паузу не снимал). Ошибок нет.
pub fn resolving(r: &Risk, op: &str) -> bool {
    holder(r, op).is_some()
}

/// Что делает: исход операции выяснен — ключ снят; оснований не осталось — пауза кошелька снята. Принимает: состояние
/// риска, ключ операции. Возвращает: None — операция на учёте кошельков не стоит (смотреть учёт по площадке); иначе
/// (ключ паузы кошелька, пауза, Lift). Ошибок нет.
pub fn resolved(r: &mut Risk, op: &str) -> Option<(String, WalletPause, Lift)> {
    let wallet = holder(r, op)?;
    let o = r.wallet_outcome.get_mut(&wallet)?;
    o.resolving.remove(op);
    let pause = o.pause.clone();
    let lift = settle(r, &wallet);
    Some((wallet, pause, lift))
}

/// Что делает: исход не выяснен за срок — операция становится «только человек», пауза кошелька остаётся. Принимает:
/// состояние риска, ключ операции. Возвращает: None — операция на учёте кошельков не стоит; иначе (ключ паузы
/// кошелька, пауза). Ошибок нет.
pub fn unresolved(r: &mut Risk, op: &str) -> Option<(String, WalletPause)> {
    let wallet = holder(r, op)?;
    let o = r.wallet_outcome.get_mut(&wallet)?;
    o.resolving.remove(op);
    o.manual = true;
    Some((wallet, o.pause.clone()))
}

/// Что делает: очередь кошелька свободна — основание «ждём очередь» снято; других нет — пауза кошелька снята.
/// Принимает: состояние риска, ключ паузы кошелька. Возвращает: снятую паузу или None (записи нет, «ждём очередь» не
/// стояло или остались другие основания). Ошибок нет.
pub fn queue_free(r: &mut Risk, wallet: &str) -> Option<WalletPause> {
    let o = r.wallet_outcome.get_mut(wallet)?;
    if !o.await_queue {
        return None;
    }
    o.await_queue = false;
    let pause = o.pause.clone();
    (settle(r, wallet) == Lift::Lifted).then_some(pause)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pause() -> WalletPause {
        WalletPause {
            name: "BingX".into(),
            venue: "bsc_dex".into(),
            why: "Продажа: исход транзакции неизвестен".into(),
            wallet: "w1".into(),
        }
    }

    /// Запись снимается, только когда не осталось ни одного основания; чужой ключ её не трогает. Ключ операции — хеш
    /// продажи EDEN из записи журнала инцидента 04.12.2026 (id 26406173, nonce 5473).
    #[test]
    fn lifts_only_when_all_grounds_are_gone() {
        let key = "0xa103fc1ffdf2738599c551e99c027a0037b39955e87800803cb494e5042cfe6f";
        let mut r = Risk::default();
        assert!(put(&mut r, "w1", pause(), How::Polled(Some(key))));
        assert!(!put(&mut r, "w1", pause(), How::AwaitQueue));
        assert!(resolving(&r, key));
        assert!(resolved(&mut r, "другой ключ").is_none());
        let (wallet, _, lift) = resolved(&mut r, key).unwrap();
        assert_eq!(
            (wallet.as_str(), lift),
            (
                "w1",
                Lift::Kept {
                    left: 0,
                    manual: true
                }
            )
        );
        assert!(r.wallet_outcome.contains_key("w1"));
        assert_eq!(queue_free(&mut r, "w1"), Some(pause()));
        assert!(r.wallet_outcome.is_empty());
        // Не выяснено за срок — «только человек»: событие очереди такую запись не снимает.
        put(&mut r, "w1", pause(), How::Polled(Some(key)));
        assert!(unresolved(&mut r, key).is_some());
        assert_eq!(queue_free(&mut r, "w1"), None);
        assert!(r.wallet_outcome["w1"].manual);
    }
}
