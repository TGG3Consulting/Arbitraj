//! Файл: venues/bsc_dex/ctx_chain.rs
//! Что делает: ревью t235 (п. 4, решение 461) — chainId сети площадки DEX окружения (dex.evm_chain_id) для горячего
//! пути (pool_gate::decide на каждый шаг пула менеджера котировки): чтение — одна загрузка OnceLock, сравнение
//! хранилища (Store::same, Arc::ptr_eq) и одна атомарная загрузка ячейки, без Store::resolve (строки областей) и без
//! замков. Механизм — тот же, что у ячеек настроек вида DEX (pools/event_flags.rs, ревью 325) и выхода шлюза
//! (gateway/setting_cell.rs watch): ячейка создаётся при первом вопросе (main.rs спрашивает при старте каждого
//! окружения площадки DEX), значение перечитывается задачей tokio по рассылке изменений хранилища — смена
//! dex.evm_chain_id в интерфейсе подхватывается на лету, без перезапуска.
//! Ячейка — поле Ctx.evm_chain (Arc): копии окружения одной площадки (with_account, clone) делят её; окружение другой
//! площадки (Ctx::for_place) получает новую. Ячейка привязана к хранилищу, с которым создана: спросили с другим
//! хранилищем (снимок решения 239) или без рантайма tokio — прямое чтение настройки, как раньше (ctx.int).
//! Кто вызывает: exec/executor/pool_gate.rs (decide), exec/executor/live_proof.rs (chain_of), main.rs (при старте).
//! От чего зависит: gateway/setting_cell.rs (watch, Cell, u64_of), settings/store.rs (same), ctx.rs (Ctx, int).
//! Настройки: dex.evm_chain_id [площадка DEX] (читается, новых настроек нет).

use std::sync::{Arc, Mutex, OnceLock};

use crate::gateway::setting_cell::{self, Cell, u64_of};
use crate::settings::store::Store;

use super::ctx::Ctx;

/// Имя настройки сети площадки DEX (решение 461: ключ записи приёмки — пара версия × сеть).
pub const NAME: &str = "dex.evm_chain_id";

/// Ячейка и хранилище, с которым она создана.
struct Slot {
    store: Store,
    cell: Arc<Cell>,
}

/// Ячейка chainId площадки (поле Ctx.evm_chain). Пустая — создаётся при первом вопросе. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct ChainCell(Arc<Local>);

#[derive(Default)]
struct Local {
    id: OnceLock<Slot>,
    presell: super::exec::presell_warm::Cache,
    atomic_executors: super::exec::executor::onchain::AtomicAttestations,
    ekubo_v2: super::pools::deployment_at_head::Cache,
    mint_club: super::pools::deployment_at_head::Cache,
    ring: super::pools::ring_acceptance::Book,
    motoswap: OnceLock<super::pools::motoswap::Cache>,
    white: super::quote::white_state::Cache,
    /// Последняя записанная причина «сеть узла не сверена» (node/chain_id.rs warn_once; решение 616, П-Н1).
    chain_warn: Mutex<Option<String>>,
}
impl ChainCell {
    /// Последняя записанная причина «сеть узла не сверена» этой площадки. Ошибок нет.
    pub(super) fn chain_warn(&self) -> &Mutex<Option<String>> {
        &self.0.chain_warn
    }

    pub(super) fn atomic_executors(&self) -> &super::exec::executor::onchain::AtomicAttestations {
        &self.0.atomic_executors
    }

    /// Кэш Motoswap создаётся по первому запросу этой площадки. Ошибок нет.
    pub(super) fn motoswap(&self) -> &super::pools::motoswap::Cache {
        self.0.motoswap.get_or_init(Default::default)
    }

    pub(super) fn presell(&self) -> &super::exec::presell_warm::Cache {
        &self.0.presell
    }
    pub(super) fn mint_club(&self) -> &super::pools::deployment_at_head::Cache {
        &self.0.mint_club
    }
    pub(super) fn ekubo_v2(&self) -> &super::pools::deployment_at_head::Cache {
        &self.0.ekubo_v2
    }
    pub(super) fn white(&self) -> &super::quote::white_state::Cache {
        &self.0.white
    }
    pub(super) fn ring_proofs(&self) -> &super::pools::ring_acceptance::Book {
        &self.0.ring
    }
}

impl Ctx {
    /// chainId сети площадки DEX окружения (dex.evm_chain_id). Горячий путь: без строк и замков (см. шапку).
    /// Возвращает: None — не задана (или не целое). Ошибок нет.
    pub fn chain_id(&self) -> Option<u64> {
        if let Some(s) = self.evm_chain.0.id.get() {
            return self.chain_from(s);
        }
        // Ячейку некому обновлять без рантайма — прямое чтение, ячейка не создаётся.
        if tokio::runtime::Handle::try_current().is_err() {
            return self.int(NAME).ok();
        }
        let s = self.evm_chain.0.id.get_or_init(|| Slot {
            store: self.settings.clone(),
            cell: setting_cell::watch(
                &self.settings,
                NAME,
                Some(self.place.id.to_string()),
                u64_of,
            ),
        });
        self.chain_from(s)
    }

    /// Значение ячейки, если она того же хранилища; иначе прямое чтение. Ошибок нет.
    fn chain_from(&self, s: &Slot) -> Option<u64> {
        if s.store.same(&self.settings) {
            s.cell.get()
        } else {
            self.int(NAME).ok()
        }
    }
}
