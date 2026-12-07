//! Файл: core/wallet_queue_gate.rs
//! Что делает: ворота новых входов по очереди транзакций кошелька DEX. Решение 231 (дополнение, п. 4; Тигран 08.11:
//! «ок») — сделка не начинается кошельком, чья очередь остановлена до выяснения (WalletQueueState::Halted: исход
//! транзакции неизвестен, узел не прочитал nonce и т. п. — venues/bsc_dex/send/settle.rs): иначе бот купит монету на
//! бирже и переведёт её на кошелёк, а продажа на DEX упрётся в остановленную очередь (QueueHalted).
//! Решение 496: (1) ворота действуют на любое направление с площадкой DEX — биржа → DEX, DEX → биржа и цикл
//! DEX ↔ DEX (раньше — только биржа → DEX): в забитой сети входы этим кошельком только добавляют транзакции в
//! очередь, которая не движется; (2) ворота закрыты и тогда, когда очередь занята сверх срока первой отмены (флаг
//! overdue события очереди: транзакция не вошла в блок за send.max_wait_blocks, идёт отмена, nonce ещё не занят).
//! Уже начатые сделки продолжаются; биржа ↔ биржа очередь кошелька не использует. Флаг — только из последнего события
//! очереди кошелька (MarketState.overdue): любое следующее событие без флага (свободна, остановлена, новая транзакция)
//! его снимает.
//! Состояние очереди — из рынка ядра (MarketState.queues по событию MarketEvent::WalletQueue; остановленная после
//! запуска — тоже событием, venues/bsc_dex/resubscribe_wallets.rs).
//! Кто вызывает: risk.rs (can_open).
//! От чего зависит: engine.rs (рынок), trade_ops.rs (вид площадки), core/types, settings (имя кошелька).
//! Настройки: нет.

use crate::core::types::{DexAccountId, Direction, WalletQueueState};
use crate::gateway::contract::VenueKind;

use super::engine::Core;

/// Почему направление не начинается из-за очереди кошелька. Принимает: ядро, направление, кошелёк направления по
/// маппингу (dex_account::of_direction_now; None — без счёта). Возвращает: None — можно; Some(причина) — очередь
/// кошелька DEX-стороны остановлена или занята сверх срока. Ошибок нет: площадки DEX в направлении нет или вид
/// площадки не известен — не мешаем (проверки готовности — risk_ready.rs).
pub fn halted_for(core: &Core, d: &Direction, wallet: Option<&DexAccountId>) -> Option<String> {
    let dex = [&d.buy_on, &d.sell_on]
        .into_iter()
        .find(|v| super::trade_ops::kind(core, v) == Ok(VenueKind::Dex))?;
    // Решение 497 (W1): ошибок записи состояния кошелька подряд не меньше wallet.persist_errors_max.
    if let Some(why) = super::wallet_persist::closed(core, dex, wallet) {
        return Some(why);
    }
    let key = (dex.clone(), wallet.cloned());
    let m = crate::market_rd!(core.inner.market);
    if let Some(WalletQueueState::Halted { reason, .. }) = m.queues.get(&key) {
        return Some(format!(
            "очередь транзакций кошелька {} на {} остановлена ({reason}) — новые сделки этим кошельком не начинаются",
            wallet.map_or("без счёта", |w| w.0.as_str()),
            dex.0
        ));
    }
    if !m.overdue.contains(&key) {
        return None;
    }
    drop(m);
    let name = wallet.map_or_else(
        || "без счёта".to_string(),
        |w| {
            let accounts = core.inner.deps.settings.accounts();
            accounts
                .wallet(&w.0)
                .map_or_else(|| w.0.clone(), |x| x.name)
        },
    );
    Some(format!(
        "кошелёк «{name}» ({}): транзакция не вошла в блок за срок, идёт отмена — новые сделки этим кошельком не начинаются",
        dex.0
    ))
}
