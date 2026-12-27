//! Файл: core/credit_watch.rs
//! Что делает: ожидаемые зачисления переводов (решение 76). Перевод (transfers.rs) до вывода регистрирует ожидание:
//! получатель, монета, ожидаемый приход; хеш вывода — только от отправителя (withdrawal_status), когда он его отдал
//! (set_tx). События баланса (credit_event.rs) прикрепляются к ожиданию; закрывает ожидание только событие:
//! - с хешем — когда хеш отправителя уже известен и совпал (пока хеша нет — событие только будит опрос; с другим
//!   хешем оно снимается при set_tx и уходит во «внешнее изменение баланса»);
//! - без хеша (поток BingX, баланс BNB) — по сумме, при единственном подходящем ожидании (credit_event.rs);
//! - и только если у получателя transfer.credit_by_event = да (флаг на момент события).
//!
//! Решение 151: у перевода сделки на DEX («вооружён» — chain_since) поступление в блокчейне может закрыть ожидание и
//! без хеша отправителя (credit_chain.rs: chain_hit; методы Ticket::set_chain, chain_hit — там же).
//!
//! Решение 525: диапазон прихода (credit_range.rs), поступления, ждущие хеш, и блокаторы (credit_park.rs), перепутанные
//! выводы (credit_cross.rs) — поля State/Expect здесь, логика там.
//!
//! Ручной ввод и вывод, «Вернуть боту», «Беру на себя» ожиданий не создают — зачислением они не считаются.
//!
//! Кто вызывает: transfers.rs, transfer_credit.rs, credit_mismatch.rs (ожидание), credit_event.rs (сверка).
//! От чего зависит: engine.rs, core/types/balance.rs.
//! Настройки: нет (сверка — credit_event.rs).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use tokio::sync::Notify;

use crate::core::types::{Asset, BalanceChange, DexAccountId, VenueId};

use super::engine::Core;

/// Ожидания и площадки, от которых приходят события. Одно на ядро.
#[derive(Default)]
pub struct Credits {
    m: Mutex<State>,
    /// Решение 525: пинок сторожа поступлений, ждущих хеш (credit_park.rs).
    pub(super) kick: Notify,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) next: u64,
    pub(super) list: HashMap<u64, Expect>,
    /// Площадки, приславшие хоть одно событие баланса: только у них «статус зачислен, события нет» — расхождение.
    pub(super) seen: HashSet<VenueId>,
    /// Решение 525: поступления, ждущие хеш отправителя, и недавно учтённые (дедуп) — credit_park.rs.
    pub(super) parked: Vec<super::credit_park::Parked>,
    pub(super) recent: Vec<(BalanceChange, tokio::time::Instant)>,
    /// Решение 525 (Б1): выводы с неизвестным диапазоном прихода без ожидания — пассивные блокаторы (credit_park.rs).
    pub(super) blockers: HashMap<u64, super::credit_park::Blocker>,
    /// Решение 525 (Б2): перепутанные выводы A↔B, ждущие ожидание B (credit_cross.rs).
    pub(super) crosses: Vec<super::credit_cross::Cross>,
    /// Решение 525 (ревью п. 2): сделки сошедшихся пар со сроком — без ложной тревоги credit_mismatch.
    pub(super) settled: Vec<(String, tokio::time::Instant)>,
}

/// Одно ожидаемое зачисление.
pub(super) struct Expect {
    pub(super) deal: String,
    pub(super) from: VenueId,
    pub(super) to: VenueId,
    pub(super) asset: Asset,
    /// Имя актива у получателя на момент перевода. Баланс биржи может сообщить только это имя.
    pub(super) recipient_ticker: String,
    pub(super) amount: Decimal,
    /// Хеш вывода от отправителя (нормализован — norm); None — ещё не известен.
    pub(super) tx: Option<String>,
    /// Прикреплённые события и закрывает ли каждое (transfer.credit_by_event на момент события).
    pub(super) hits: Vec<(BalanceChange, bool)>,
    pub(super) wake: Arc<Notify>,
    /// Решение 132: кошелёк DEX перевода (получатель или отправитель — DEX); событие другого кошелька — не наше.
    pub(super) account: Option<DexAccountId>,
    /// Решение 151: перевод сделки на DEX — момент запроса вывода; приход в блокчейне может закрыть ожидание без
    /// хеша от отправителя (credit_chain.rs). None — только как в решении 76.
    pub(super) chain_since: Option<DateTime<Utc>>,
    /// Решение 151: поступление, засчитанное зачислением по блокчейну.
    pub(super) chain_hit: Option<BalanceChange>,
    /// Решение 525: доказуемый диапазон прихода (credit_range.rs); None — точка amount ± допуск.
    pub(super) range: Option<super::credit_range::Range>,
    /// Решение 525 (Б2): хеш прихода другого вывода, принятый этим ожиданием (credit_cross.rs); None — только свой.
    pub(super) accept_tx: Option<String>,
    /// Решение 715: начало ожидания (до запроса вывода) — событие раньше него не приход этого перевода (credit_bare.rs).
    pub(super) since: DateTime<Utc>,
}

impl Expect {
    /// Решение 525: подходит ли приход. У перевода, засчитываемого по блокчейну (chain_since), с диапазоном — по
    /// диапазону; иначе — точка (credit_match::fits). Ошибок нет.
    pub(super) fn covers(&self, got: Decimal, tol: Decimal) -> bool {
        match (&self.range, self.chain_since) {
            (Some(r), Some(_)) => r.contains(got),
            _ => super::credit_match::fits(self.amount, got, tol),
        }
    }

    /// Тот же кошелёк DEX (решение 132): у события и ожидания счёт известен и различается — не наше. Ошибок нет.
    pub(super) fn same_wallet(&self, b: &BalanceChange) -> bool {
        match (&self.account, &b.account) {
            (Some(a), Some(x)) => a == x,
            _ => true,
        }
    }

    /// Событие этого перевода: без хеша — да; с хешем — только если хеш отправителя известен и совпал.
    pub(super) fn ours(&self, b: &BalanceChange) -> bool {
        match (&b.tx_hash, &self.tx) {
            (None, _) => true,
            (Some(h), Some(tx)) => norm(h) == *tx || self.accept_tx == Some(norm(h)),
            (Some(_), None) => false,
        }
    }
}

/// Хеш для сравнения: без «0x» и хвоста «:N», в нижнем регистре (gateway/tx_hash.rs, решение 624). Ошибок нет.
pub fn norm(h: &str) -> String {
    crate::gateway::tx_hash::norm(h)
}

/// Ожидание перевода; при удалении снимается.
pub struct Ticket {
    pub(super) core: Core,
    pub(super) id: u64,
    pub wake: Arc<Notify>,
}

impl Ticket {
    /// Хеш вывода от отправителя известен. Решение 525: события с другим хешем уходят в список ждущих хеш
    /// (credit_park.rs) со сроком transfer.max_time_s; ждущее поступление с этим хешем прикрепляется к ожиданию.
    /// Возвращает: события с другим хешем, которые некуда отложить (срок не задан) — вызывающий пишет их во «внешнее
    /// изменение баланса». Ошибок нет.
    pub fn set_tx(&self, tx: &str) -> Vec<BalanceChange> {
        let ttl = self
            .scope()
            .and_then(|(to, a)| super::credit_park::ttl(&self.core, &to, &a).ok());
        let mut st = lock(&self.core);
        let Some(e) = st.list.get_mut(&self.id) else {
            return Vec::new();
        };
        e.tx = Some(norm(tx));
        let hits = std::mem::take(&mut e.hits);
        let (keep, foreign): (Vec<_>, Vec<_>) = hits.into_iter().partition(|(b, _)| e.ours(b));
        e.hits = keep;
        let (out, cross) = super::credit_park::set_tx(&mut st, self.id, foreign, ttl);
        drop(st);
        super::credit_park::kick(&self.core);
        if let Some(r) = cross {
            tokio::spawn(super::credit_cross_report::report(self.core.clone(), r));
        }
        out
    }

    /// Получатель и монета ожидания. None — ожидания нет. Ошибок нет.
    pub(super) fn scope(&self) -> Option<(VenueId, Asset)> {
        lock(&self.core)
            .list
            .get(&self.id)
            .map(|e| (e.to.clone(), e.asset.clone()))
    }

    /// Кошелёк DEX перевода (решение 132): события баланса другого кошелька к этому ожиданию не прикрепляются.
    /// Принимает: счёт. Ошибок нет.
    pub fn set_account(&self, acc: Option<DexAccountId>) {
        if let Some(e) = lock(&self.core).list.get_mut(&self.id) {
            e.account = acc;
        }
    }

    /// Событие, закрывающее ожидание (своё — Expect::ours — и закрытие включено). Ошибок нет.
    pub fn closing(&self) -> Option<BalanceChange> {
        let st = lock(&self.core);
        let e = st.list.get(&self.id)?;
        e.hits
            .iter()
            .find(|(b, close)| *close && e.ours(b))
            .map(|(b, _)| b.clone())
    }

    /// Точный ожидаемый приход регистрации, до допуска сверки событий.
    pub(super) fn expected(&self) -> Option<Decimal> {
        lock(&self.core).list.get(&self.id).map(|e| e.amount)
    }

    /// Индивидуальное событие подтверждает выбор лога при опросе и при выключенном закрытии по WS.
    pub(super) fn amount_observed(&self, tx: &str) -> Option<Decimal> {
        let state = lock(&self.core);
        let expected = state.list.get(&self.id)?;
        let hit = expected.hits.iter().find(|(hit, _)| {
            hit.delta == expected.amount
                && hit.tx_hash.as_deref().is_some_and(|h| norm(h) == norm(tx))
        })?;
        Some(hit.0.delta)
    }

    /// Ранний сигнал нужен только для опроса записи депозита. При двух
    /// ожиданиях одного актива на бирже даже одинаковая сумма не различает их.
    pub(super) fn unique_deposit_hint(&self) -> Option<Decimal> {
        let state = lock(&self.core);
        let expected = state.list.get(&self.id)?;
        if state
            .list
            .values()
            .filter(|e| e.to == expected.to && e.recipient_ticker == expected.recipient_ticker)
            .count()
            != 1
        {
            return None;
        }
        expected
            .hits
            .iter()
            .find(|(hit, _)| {
                hit.kind == crate::core::types::BalanceKind::Deposit
                    && hit.delta == expected.amount
                    && expected.ours(hit)
            })
            .map(|(hit, _)| hit.delta)
    }

    /// Пришло ли своё событие (закрывает оно или нет). Ошибок нет.
    pub fn has_event(&self) -> bool {
        let st = lock(&self.core);
        st.list
            .get(&self.id)
            .is_some_and(|e| e.hits.iter().any(|(b, _)| e.ours(b)))
    }

    /// Присылала ли площадка с запуска своё событие поступления (Deposit, не own, приход; решение 575). Ошибок нет.
    pub fn venue_seen(&self, v: &VenueId) -> bool {
        lock(&self.core).seen.contains(v)
    }
}

impl Drop for Ticket {
    /// Решение 525: незакрывшие прикреплённые поступления — в список ждущих хеш (credit_park::retire), синхронно под
    /// замком: отменённая задача перевода поступление не теряет.
    fn drop(&mut self) {
        let ttl = self
            .scope()
            .and_then(|(to, a)| super::credit_park::ttl(&self.core, &to, &a).ok());
        let mut st = lock(&self.core);
        if let Some(e) = st.list.remove(&self.id) {
            super::credit_park::retire(&mut st, e, ttl);
        }
        drop(st);
        super::credit_park::kick(&self.core);
    }
}

/// Состояние под замком. Ошибок нет.
pub(super) fn lock(core: &Core) -> std::sync::MutexGuard<'_, State> {
    core.inner
        .credits
        .m
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Регистрирует ожидаемое зачисление. Принимает: сделку, откуда, куда, монету, ожидаемый приход. Возвращает: ожидание
/// (снимается при удалении). Ошибок нет.
pub fn register(
    core: &Core,
    deal: &str,
    from: &VenueId,
    to: &VenueId,
    asset: &Asset,
    amount: Decimal,
) -> Ticket {
    let wake = Arc::new(Notify::new());
    let recipient_ticker = super::venue_ticker::ticker_on(core, asset, to);
    let mut st = lock(core);
    st.next += 1;
    let id = st.next;
    let e = Expect {
        deal: deal.to_string(),
        from: from.clone(),
        to: to.clone(),
        asset: asset.clone(),
        recipient_ticker,
        amount,
        tx: None,
        hits: Vec::new(),
        wake: wake.clone(),
        account: None,
        chain_since: None,
        chain_hit: None,
        range: None,
        accept_tx: None,
        since: Utc::now(),
    };
    st.list.insert(id, e);
    Ticket {
        core: core.clone(),
        id,
        wake,
    }
}

/// Тот же актив (решение 211, ревью К2) — как Asset::eq: адреса у обоих — по адресу; адреса нет у обоих — по тикеру;
/// адрес только у одного — разные активы (событие площадки без адреса уже переведено в монету ядра —
/// credit_event::on_change, venue_ticker::asset_back). Ошибок нет.
pub fn same_asset(a: &Asset, b: &Asset) -> bool {
    a == b
}

#[cfg(test)]
mod chain_identity_tests {
    use super::*;
    use crate::core::types::ChainId;

    /// Coinbase publishes this identical address on Base, Ethereum and Arbitrum:
    /// https://www.coinbase.com/cbbtc . Each network has its own transfers.
    #[test]
    fn same_cbbtc_address_does_not_credit_another_network() {
        let asset = |network: &str| Asset {
            chain: Some(ChainId(network.into())),
            ticker: "cbBTC".into(),
            contract: Some(alloy_primitives::address!(
                "cbB7C0000aB88B473b1f5aFd9ef808440eed33Bf"
            )),
        };
        for chain in ["base", "ethereum", "arbitrum"] {
            for other in ["base", "ethereum", "arbitrum"] {
                assert_eq!(same_asset(&asset(chain), &asset(other)), chain == other);
            }
        }
    }
}
