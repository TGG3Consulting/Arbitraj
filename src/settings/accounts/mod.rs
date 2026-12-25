//! Файл: settings/accounts/mod.rs
//! Что делает: кошельки DEX и маппинг «строка → кошелёк» (решение 132, экран «Маппинг кошельков»): записи в памяти и
//! чтение. Кошелёк — «счёт» внутри одной площадки DEX: id (выдаёт система), имя (задаёт Тигран), ИМЯ секрета ключа в
//! зашифрованном файле (сам ключ здесь не хранится никогда — docs/SECURITY.md), адрес своего исполнителя ArbExecutor,
//! ключ очереди транзакций (storage/wallet_queue.rs). Строки маппинга: id биржи (CEX из реестра шлюза), ROW_DEX_DEX
//! (циклы DEX ↔ DEX) и ROW_PROBE (пробы налогов, оценки разрешений и сигналы — только симуляции, без денег).
//! Изменения — edit.rs (история «было/стало» и журнал), загрузка — db.rs, перенос старого кошелька — migrate.rs.
//! Решение 401 (ревью t186, Н1): снимок кошельков и маппинга за ArcSwap (snap) — чтение без замка и без копии записи для
//! горячего пути котировки (with_wallet); снимок обновляется после каждой записи в память (publish).
//! Решение 432 (две сети): кошелёк один на все сети; исполнитель и очередь nonce — по площадке DEX сети (chain_exec.rs:
//! Wallet::at, with_wallet_at, set_executor_at); домашняя площадка — прежние поля и прежний ключ очереди.
//! Решение 540 (517 п. 7): в новой базе строки маппинга — по сети («строка@площадка DEX сети», net_rows.rs), у каждой
//! сети свои кошельки; в старой базе строка — как раньше (один кошелёк на все сети процесса).
//! Кто вызывает: settings/store.rs (создаёт при загрузке, Store::accounts), ядро (core/dex_account.rs), адаптер DEX
//! (venues/bsc_dex/ctx.rs), api/wallets*.rs.
//! От чего зависит: storage/db.rs, storage/journal.rs, arc-swap (снимок).
//! Настройки: нет (это не настройки каталога: свои таблицы и своя история).

pub mod chain_exec;
pub mod db;
pub mod edit;
pub mod edit_address;
pub mod edit_list;
pub mod edit_flash;
pub mod edit_map;
pub mod edit_version;
pub mod mark;
pub mod migrate;
pub mod net_rows;

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use serde::Serialize;

use crate::storage::db::Db;
use crate::storage::journal::Journal;

/// Строка маппинга циклов DEX ↔ DEX (решение 132).
pub const ROW_DEX_DEX: &str = "dex_dex";
/// Строка маппинга «пробы и сигналы»: налоги, крючки, оценка разрешений, сигналы циклов — симуляции от адреса
/// кошелька без отправки транзакций (решение 132, дополнение — docs/DECISIONS.md).
pub const ROW_PROBE: &str = "probe";

/// Кошелёк DEX. Ключа нет — только имя секрета.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Wallet {
    pub id: String,
    pub name: String,
    /// Имя секрета приватного ключа в зашифрованном файле (secrets.enc).
    pub secret: String,
    /// Адрес исполнителя ArbExecutor этого кошелька (0x…); None — не развёрнут.
    pub executor: Option<String>,
    /// Решение 272: версия исполнителя по коду в сети (exec/executor/onchain.rs записывает после сверки): «v1» — без
    /// executeNative, «v2» — с ним. None — не сверена (так у всех, развёрнутых до решения 272) — как v1.
    pub executor_version: Option<String>,
    /// Ревью 272 (А1): адрес обёртки нативной монеты, записанный в исполнитель v2 при развёртывании (слот хранилища,
    /// onchain.rs читает при сверке, 0x… в нижнем регистре). None — не v2 или не сверен. Нативный BNB через исполнитель
    /// идёт, только если он равен dex.native_wrapped (exec/executor/mod.rs::native_block).
    pub executor_wrapped: Option<String>,
    /// Решение 622: публичный адрес ключа (0x…) — для чтения пулов при закрытых секретах; None — не записан. Деньги его не
    /// читают (edit_address.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Ключ строки очереди транзакций в storage/wallet_queue.rs.
    pub queue_key: String,
    pub created_at: String,
    /// Решение 432: исполнители кошелька на площадках DEX других сетей (id площадки → адрес, версия, обёртка; таблица
    /// dex_wallet_exec, chain_exec.rs). Исполнитель домашней площадки (где кошелёк заведён — начало queue_key) — поля
    /// выше, как до решения 432. В JSON — только если не пусто.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub chains: BTreeMap<String, chain_exec::ExecAt>,
    /// Решение 566: заёмщик FlashCycle по площадкам DEX (id площадки → адрес, исполнитель, версия; таблица
    /// dex_wallet_flash, edit_flash.rs). В JSON — только если не пусто.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub flash: BTreeMap<String, edit_flash::FlashAt>,
}

/// Всё состояние в памяти.
#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    pub(crate) wallets: BTreeMap<String, Wallet>,
    /// Строка → id кошелька (у строки DEX ↔ DEX — первый кошелёк списка, решение 573).
    pub(crate) map: BTreeMap<String, String>,
    /// Решение 573: строка DEX ↔ DEX → кошельки по порядку (edit_list.rs; действующий список — list_at).
    pub(crate) lists: BTreeMap<String, Vec<String>>,
    /// id кошелька, созданного переносом старого ключа (migrate.rs); None — переноса не было.
    pub(crate) legacy: Option<String>,
    /// Перенос выполнен или не нужен (больше не пробовать).
    pub(crate) migrated: bool,
    /// Следующий номер id кошелька (id не переиспользуются: старые сделки и очередь ссылаются на id).
    pub(crate) next: u64,
    /// Решение 566 (Б3): кошельки, привязанные к строкам не DEX ↔ DEX (пересчитывает publish — edit_flash::sealed).
    pub(crate) foreign: std::collections::BTreeSet<String>,
}

/// Кошельки и маппинг. Дешёво клонируется.
#[derive(Clone)]
pub struct Accounts {
    pub(crate) db: Db,
    pub(crate) journal: Journal,
    pub(crate) st: Arc<RwLock<State>>,
    /// Изменения — строго по одному.
    pub(crate) writer: Arc<tokio::sync::Mutex<()>>,
    /// Сигнал «кошельки или маппинг изменились» (адаптер DEX пересобирает слежение за кошельками). Ошибок нет.
    pub(crate) changed: Arc<tokio::sync::watch::Sender<u64>>,
    /// Что переносить (migrate.rs, задаёт main.rs).
    pub(crate) legacy: Arc<RwLock<Option<migrate::LegacyCfg>>>,
    /// Решение 401 (ревью t186, Н1): снимок состояния для чтения без замка (with_wallet); обновляет publish.
    pub(crate) snap: Arc<arc_swap::ArcSwap<State>>,
    /// Решение 622: сверка адреса кошелька с ключом (edit_address.rs).
    pub(crate) address: Arc<edit_address::Seen>,
}

impl Accounts {
    /// Копия состояния под замком чтения. Ошибок нет.
    pub(crate) fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.st.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Решение 401 (ревью t186, Н1): снимок — заново после записи в память (вызывают места записи: edit.rs, edit_map.rs,
    /// migrate.rs). Ошибок нет.
    pub(crate) fn publish(&self) {
        let st = edit_flash::sealed(self.read().clone());
        self.snap.store(Arc::new(st));
    }

    /// Решение 401 (ревью t186, Н1): кошелёк счёта (или строки «Пробы» при None) — из снимка без замка и без копии записи;
    /// для горячего пути котировки (адрес и версия исполнителя). Принимает: id счёта, что сделать с кошельком (None —
    /// кошелька нет). Возвращает: итог `f`. Ошибок нет.
    pub fn with_wallet<R>(&self, account: Option<&str>, f: impl FnOnce(Option<&Wallet>) -> R) -> R {
        let s = self.snap.load();
        let id = match account {
            Some(id) => Some(id),
            None => s.map.get(ROW_PROBE).map(String::as_str),
        };
        f(id.and_then(|i| s.wallets.get(i)))
    }

    /// Подписка на «кошельки или маппинг изменились». Ошибок нет.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Все кошельки по id. Ошибок нет.
    pub fn wallets(&self) -> Vec<Wallet> {
        self.read().wallets.values().cloned().collect()
    }

    /// Кошелёк по id. None — нет такого. Ошибок нет.
    pub fn wallet(&self, id: &str) -> Option<Wallet> {
        self.read().wallets.get(id).cloned()
    }

    /// id кошелька строки маппинга (id биржи, ROW_DEX_DEX, ROW_PROBE). None — строки нет. Ошибок нет.
    pub fn row(&self, row: &str) -> Option<String> {
        self.read().map.get(row).cloned()
    }

    /// Все строки маппинга (строка, id кошелька). Ошибок нет.
    pub fn rows(&self) -> Vec<(String, String)> {
        let st = self.read();
        st.map.iter().map(|(r, w)| (r.clone(), w.clone())).collect()
    }

    /// Строки маппинга, к которым привязан кошелёк. Ошибок нет.
    pub fn rows_of(&self, id: &str) -> Vec<String> {
        let st = self.read();
        st.map
            .iter()
            .filter(|(_, w)| w.as_str() == id)
            .map(|(r, _)| r.clone())
            .collect()
    }

    /// Кошелёк переноса (решение 132, пункт 5): им ведутся сделки, начатые до решения (без id счёта). Ошибок нет.
    pub fn legacy(&self) -> Option<String> {
        self.read().legacy.clone()
    }

    /// Предупреждения «деньги смешиваются»: кошелёк привязан больше чем к одной строке (решение Тиграна: можно, но
    /// экран предупреждает). Строка «пробы» денег не двигает и в смешивание не входит.
    /// Возвращает: (кошелёк, его денежные строки). Ошибок нет.
    pub fn shared(&self) -> Vec<(Wallet, Vec<String>)> {
        self.wallets()
            .into_iter()
            .map(|w| {
                let mut rows = self.rows_of(&w.id);
                rows.retain(|r| r != ROW_PROBE);
                (w, rows)
            })
            .filter(|(_, rows)| rows.len() > 1)
            .collect()
    }
}
