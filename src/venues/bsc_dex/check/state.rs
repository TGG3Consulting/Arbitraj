//! Файл: venues/bsc_dex/check/state.rs
//! Что делает: итоги проверок в памяти — налоги монет (CoinCheck), влияние крючков пулов (PoolCheck), газ обмена
//! по пулу из пробного обмена (покупка, продажа), налоги монеты В КАЖДОМ пуле (решение 146), итог сверки пула с
//! квотером. По ним котировка решает, какие пулы можно использовать: пока проверка не закончена — торговли нет
//! (решения 30, 32).
//! Кто вызывает: check/cycle.rs, check/taxes.rs, check/hooks_probe.rs, quote/quoter.rs (пишут), quote/direct.rs,
//! quote/select.rs (читают).
//! От чего зависит: core/types (CoinCheck, PoolCheck, PoolRef, Side), check/deal_taxes.rs (DealTax, Overlay).
//! Решение 572 (этап 2 DEX ↔ DEX): peer — рыночные итоги у итогов вселенной (check/state_peer.rs): налоги монеты, факты
//! пула и сверка с квотером при промахе своего читаются у рынка; поколение = своё + рыночное. У рынка peer = None.
//! Решение 583: want — приоритет пробы (check/probe_want.rs), progress — счётчики хода (check/tax_progress.rs); у pinned — те же.
//! Решение 583 (В3 критики): PoolFacts / PoolTaxes — check/state_facts.rs (pub use), методы решения 583 — check/state_583.rs.
//! Настройки: нет.
//! Решение 352: поколение итогов (generation) — растёт на каждую запись налогов монеты и фактов пула (эпоха котировки,
//! signal_epoch.rs).
//! Решение 211 (фаза 2b): монета — адрес контракта BSC. Налоги монеты и газ перевода хранятся по АДРЕСУ, а не по
//! тикеру: показное имя монеты ядра может меняться (тикер большинства площадок), а у одного адреса под разными
//! тикерами — одна проверка. Нативная монета (решение 62) — по адресу своей обёртки (dex.native_wrapped).
//! Решение 409 (t194): факты пулов — check/pool_facts_store.rs (без замка на чтение, за Arc; pool_arc — без копии).
//! Решение 239: pinned — копия итогов проверок нужных токенов и пулов на момент снимка котировки
//! (venues/bsc_dex/frozen.rs): налоги монет и пулов, газ обменов и разрешений, крючки, сверка с квотером — котировка
//! по снимку читает их такими, какими они были в момент решения, а не после нового замера.
//! Дополнение 10.11 к 247/252 (t78, Тигран: согласовано): налоги, перепроверенные кошельком сделки, — отдельно, по id
//! сделки (deals; check/deal_taxes.rs); общие (coins, pools.taxes) — только от кошелька строки «Пробы». Котировка и
//! исполнение продажи ЭТОЙ сделки получают копию с наложением (over): coin() и pool() отдают налоги сделки поверх общих.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;

use crate::core::types::{CoinCheck, PoolRef};

use super::deal_taxes::{DealTax, Overlay};

pub use super::state_facts::{PoolFacts, PoolTaxes};

/// Пустые факты пула (проверок не было) — общий Arc для pool_arc.
static EMPTY: std::sync::LazyLock<Arc<PoolFacts>> = std::sync::LazyLock::new(|| Arc::new(PoolFacts::default()));

/// Хранилище итогов проверок. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Checks {
    pub(super) coins: Arc<RwLock<HashMap<Address, CoinCheck>>>,
    /// Решение 409 (t194, п. а): факты пулов без замка на чтение, за Arc (check/pool_facts_store.rs).
    pub(super) pools: Arc<super::pool_facts_store::PoolFactsStore>,
    /// Газ перевода монеты из кошелька (gasUsed пробного перевода) — для стоимости вывода.
    transfer_gas: Arc<RwLock<HashMap<Address, u64>>>,
    /// Газ нативного перевода монеты сети (dex.native_ticker) из кошелька (решение 62) — check/native_probe.rs.
    native_transfer_gas: Arc<RwLock<HashMap<Address, u64>>>,
    /// t78: итоги перепроверки налогов кошельком сделки — по (id сделки, адрес монеты) (check/deal_taxes.rs).
    pub(super) deals: Arc<RwLock<HashMap<(String, Address), DealTax>>>,
    /// t78: налоги продажи одной сделки поверх общих (Checks::for_exit); None — общие.
    pub(super) over: Option<Arc<Overlay>>,
    /// Решение 352: поколение итогов, от которых зависит котировка (налоги монет, факты пулов) — растёт на каждую
    /// запись set_coin / update_pool; часть эпохи котировки (signal_epoch.rs). У снимка (pinned) — свой счётчик.
    generation: Arc<std::sync::atomic::AtomicU64>,
    /// Решение 572: у итогов вселенной DEX ↔ DEX — рыночные итоги, только чтение при промахе своего (state_peer.rs).
    pub(super) peer: Option<Arc<super::state_peer::Peer>>,
    /// Решение 583 (A): факты пробы с диска площадки рынка (check/facts_use.rs Disk).
    pub(super) facts: Arc<super::facts_use::Disk>,
    /// Решение 583 (B): приоритет пробы — «ждёт» отбора кругов и рёбра графа (check/probe_want.rs).
    pub(super) want: Arc<super::probe_want::Want>,
    /// Решение 583 (C): счётчики хода пробы (check/tax_progress.rs).
    pub(super) progress: Arc<super::tax_progress::Progress>,
    /// Решение 617: взгляд котировки продажи пути «биржа → DEX» (check/hook_code.rs for_path_sale); иначе — нет.
    pub(super) path_sale: bool,
}

impl Checks {
    /// Записывает проверку монеты — по адресу контракта (решение 211). Монета без адреса не записывается: налоги
    /// меряются пробным обменом в пуле, а пул всегда знает адрес токена. Ошибок нет.
    pub fn set_coin(&self, c: CoinCheck) {
        let Some(a) = c.asset.contract else {
            return;
        };
        let mut m = self.coins.write().unwrap_or_else(|p| p.into_inner());
        m.insert(a, c);
        // Ревью t160 Н4: поколение — под замком записи, вместе с итогом.
        self.bump();
        drop(m);
    }

    /// Решение 352: поколение итогов (налоги монет, факты пулов). Ошибок нет.
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire) + super::state_peer::generation(self)
    }

    /// Решение 352: итог записан — поколение растёт (после записи: читающий новое поколение видит новый итог).
    pub(super) fn bump(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// Проверка монеты по адресу контракта (t78: у копии продажи сделки — итог перепроверки кошельком сделки, если есть).
    /// None — не было.
    pub fn coin(&self, token: &Address) -> Option<CoinCheck> {
        if let Some(c) = self.over.as_ref().and_then(|o| o.coins.get(token)) {
            return Some(c.clone());
        }
        self.coins
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(token)
            .cloned()
            .or_else(|| super::state_peer::coin(self, token))
    }

    /// Решение 750: общая проверка монеты — без итога кошелька сделки поверх. Для промежуточной: перепроверка после отката продажи
    /// (check/recheck.rs sale) меряет кошельком сделки пулы и такой монеты, но её вердикт для сделки остаётся общим — иначе одна
    /// неудачная проба закрыла бы продаже все пути через неё. None — не было. Ошибок нет.
    pub fn coin_common(&self, token: &Address) -> Option<CoinCheck> {
        let own = self.coins.read().unwrap_or_else(|p| p.into_inner()).get(token).cloned();
        own.or_else(|| super::state_peer::coin(self, token))
    }

    /// Проверка монеты ядра (по её адресу; монета без адреса — None). Ошибок нет.
    pub fn coin_of(&self, asset: &crate::core::types::Asset) -> Option<CoinCheck> {
        asset.contract.and_then(|a| self.coin(&a))
    }

    /// Записывает газ перевода монеты (по адресу контракта). Ошибок нет.
    pub fn set_transfer_gas(&self, token: Address, gas: u64) {
        self.facts.forget_gas(&token);
        self.transfer_gas
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(token, gas);
    }

    /// Газ перевода монеты (по адресу контракта); свежего нет — с диска, пока не истёк (583, facts_gas.rs). None — не измерен.
    pub fn transfer_gas(&self, token: &Address) -> Option<u64> {
        self.transfer_gas
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(token)
            .copied()
            .or_else(|| self.facts.gas(token))
    }

    /// Записывает газ нативного перевода монеты (решение 62; ключ — адрес обёртки). Ошибок нет.
    pub fn set_native_transfer_gas(&self, token: Address, gas: u64) {
        self.native_transfer_gas
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(token, gas);
    }

    /// Газ нативного перевода монеты (по адресу обёртки). None — не измерен.
    pub fn native_transfer_gas(&self, token: &Address) -> Option<u64> {
        self.native_transfer_gas
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(token)
            .copied()
    }

    /// Решение 239: копия итогов проверок на этот момент (снимок котировки, frozen.rs) — только переданные токены
    /// (проверка монеты, газ перевода) и пулы; своя память, новые замеры в неё не попадают. Чего не передали — в копии
    /// нет (котировка по снимку такой пул или монету не использует: «не проверено»). Принимает: адреса токенов, ссылки
    /// пулов. Возвращает: Checks. Ошибок нет.
    pub fn pinned<'a>(
        &self,
        tokens: &[Address],
        pools: impl IntoIterator<Item = &'a PoolRef>,
    ) -> Checks {
        let pick = |m: &RwLock<HashMap<Address, u64>>| -> HashMap<Address, u64> {
            let m = m.read().unwrap_or_else(|p| p.into_inner());
            tokens
                .iter()
                .filter_map(|t| m.get(t).map(|v| (*t, *v)))
                .collect()
        };
        let coins = {
            let m = self.coins.read().unwrap_or_else(|p| p.into_inner());
            tokens
                .iter()
                .filter_map(|t| m.get(t).map(|c| (*t, c.clone())))
                .collect()
        };
        // Решение 409: факты пулов — тот же Arc (без копии), ячейки свои.
        let pools = pools
            .into_iter()
            .filter_map(|r| super::state_peer::snap(self, r).map(|f| (r.clone(), f)))
            .collect();
        Checks {
            coins: Arc::new(RwLock::new(coins)),
            pools: Arc::new(super::pool_facts_store::PoolFactsStore::from_map(pools)),
            transfer_gas: Arc::new(RwLock::new(pick(&self.transfer_gas))),
            native_transfer_gas: Arc::new(RwLock::new(pick(&self.native_transfer_gas))),
            deals: Default::default(),
            over: self.over.clone(),
            generation: Default::default(),
            // Решение 572: рыночные итоги вселенной — те же (у рынка None).
            peer: super::state_peer::pinned(self),
            want: self.want.clone(),
            progress: self.progress.clone(),
            facts: self.facts.clone(),
            path_sale: self.path_sale,
        }
    }

    /// Решение «335 (лесенка влияния)» × 363, ревью 3: отметка итога крючка пула — блок замера на блоке и время итога
    /// (меняется при каждой записи влияния: цикл, проба перед сделкой, перемер) — без копии всех фактов пула. Для
    /// свежести допуска в коробе подбора (quote/usable_reuse.rs). Ошибок нет.
    pub fn hook_mark(&self, r: &PoolRef) -> (Option<u64>, Option<chrono::DateTime<chrono::Utc>>) {
        let f = super::state_peer::pool(self, r);
        let f = f.as_deref();
        (
            f.and_then(|f| f.hook_head.as_ref().map(|h| h.0)),
            f.and_then(|f| f.hook.as_ref().and_then(|c| c.checked_at)),
        )
    }

    /// Факты о пуле (пустые, если проверок не было); t78: у копии продажи сделки налоги пула — из перепроверки кошельком
    /// сделки, если пул в ней пробовался. Ошибок нет.
    pub fn pool(&self, r: &PoolRef) -> PoolFacts {
        PoolFacts::clone(&self.pool_arc(r))
    }

    /// Решение 409 (t194, п. а): то же, что pool, без копии фактов и без замка — для горячего пути котировки
    /// (quote/select.rs, на каждый пул). Копия только у копии продажи сделки с налогами пула поверх общих (t78).
    /// Ошибок нет.
    pub fn pool_arc(&self, r: &PoolRef) -> Arc<PoolFacts> {
        let f = super::state_peer::pool(self, r).unwrap_or_else(|| EMPTY.clone());
        match self.over.as_ref().and_then(|o| o.pools.get(r)) {
            Some(t) => {
                let mut f = PoolFacts::clone(&f);
                f.taxes = t.clone();
                Arc::new(f)
            }
            None => f,
        }
    }

    /// Налоги всех пулов этого хранилища (t78: пустое хранилище перепроверки кошельком сделки — что она измерила;
    /// check/deal_taxes.rs). Ошибок нет.
    pub fn pool_taxes(&self) -> HashMap<PoolRef, Option<PoolTaxes>> {
        let mut out = HashMap::new();
        self.pools.for_each(|r, f| {
            out.insert(r.clone(), f.taxes.clone());
        });
        out
    }

    /// Изменяет факты о пуле. Принимает: ссылку и функцию. Ошибок нет.
    pub fn update_pool(&self, r: &PoolRef, f: impl FnOnce(&mut PoolFacts)) {
        self.update_pool_if(r, |facts| {
            f(facts);
            true
        });
    }

    /// Решение 352 × «335 (лесенка влияния)», ревью 3: как update_pool, но поколение итогов (эпоха котировки) растёт,
    /// только если `f` что-то записал (вернул true) — проба, которая ничего не пишет, эпоху не сбрасывает.
    /// Принимает: пул, правку. Возвращает: записано ли. Ошибок нет.
    pub fn update_pool_if(&self, r: &PoolRef, f: impl FnOnce(&mut PoolFacts) -> bool) -> bool {
        // Ревью t160 Н4: поколение — под замком записи, вместе с фактами (решение 409: замок писателя фактов пулов).
        self.pools.update(r, f, || self.bump())
    }
}
