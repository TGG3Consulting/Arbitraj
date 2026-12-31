//! Isolated ledger and empty exchange registry for offline core regressions.
//! Основная база — arb.sqlite: имя ledger.sqlite совпало бы с файлом учёта (storage/ledger_db.rs LEDGER_FILE), и два
//! соединения (журнал/настройки и поток учёта) писали бы в один файл — «database is locked».
use super::{deps::Deps, engine::Core};
use crate::gateway::registry::Registry;
use crate::notify::dispatch::Notifier;
use crate::settings::store::Store;
use crate::storage::{db::Db, journal::Journal};
use std::path::Path;
use tokio::sync::broadcast;

/// Ядро на своей папке. Основная база — state.sqlite: файл учёта ядра Db открывает рядом под именем ledger.sqlite
/// (storage/ledger_db.rs path_near). Прежде основная база сама называлась ledger.sqlite — основная база и учёт были
/// ОДНИМ файлом с двумя писателями (очередь журнала и писатель учёта), и запись учёта ловила «database is locked»
/// (нестабильный тест channel_cost_recovery … recorded_fixed_transfer…, №48). Ошибок нет: сбой открытия — паника теста.
pub(super) async fn open(path: &Path) -> Core {
    let db = Db::open(&path.join("state.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(32);
    let (tx, _) = broadcast::channel(32);
    let journal = Journal::new(db.clone(), tx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: crate::secrets::Vault::locked(path.join("secrets.enc")),
        journal: journal.clone(),
    };
    Core::start(Deps {
        gw: Registry::new(),
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 32,
        data_dir: path.into(),
    })
    .await
}
