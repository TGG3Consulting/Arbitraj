//! Файл: tests/bsc_dex_queue.rs
//! Что делает: очередь кошелька DEX переживает перезапуск (SQLite, storage/wallet_queue.rs): «остановлена до ручной
//! проверки» остаётся остановленной; «ждёт итога» при запуске становится «остановлена» (исход неизвестен);
//! снятие вручную — свободна.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::wallet::{nonce, queue_store}, arb::storage (настоящая SQLite во временной папке).

use alloy_primitives::B256;
use chrono::Utc;
use tokio::sync::broadcast;

use arb::core::types::WalletQueueState;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use arb::venues::bsc_dex::wallet::queue_store;

/// Окружение на базе в папке (та же папка — «перезапуск»).
async fn ctx(d: &std::path::Path) -> Ctx {
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    // Решение 132: очередь — своя у кошелька (ключ очереди записи кошелька); кошелёк создаётся один раз на базу.
    let a = settings.accounts();
    let id = match a.wallets().first() {
        Some(w) => w.id.clone(),
        None => {
            let id = a.reserve_id().await.unwrap();
            a.add(&id, "тест", "wallet.test.key", "bsc_dex", "тест")
                .await
                .unwrap();
            id
        }
    };
    {
        let c = Ctx {
            account: Some(id),
            // Без потока записи: он держал бы настройки, а с ними и базу, после её закрытия (stop).
            raw: RawLog::without_writer(settings.clone()),
            pace: Default::default(),
            failover: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            place: arb::venues::bsc_dex::ctx::Place::BSC,
            chains: Default::default(),
            index: Default::default(),
            settings,
            vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
            http: reqwest::Client::new(),
            journal,
        };
        // Решение 416: тикер газа площадки DEX — настройка (dex.gas_ticker).
        c.settings
            .set(
                "dex.gas_ticker",
                arb::settings::scope::Scope::Venue("bsc_dex".into()),
                Some(serde_json::json!("BNB")),
                "тест",
            )
            .await
            .unwrap();
        c
    }
}

/// Остановка процесса: база закрыта целиком, её писатели дописали своё. Иначе «перезапуск» открывает файлы при живом прежнем писателе
/// кошелька: после каждого задания он ещё пишет отметки зеркала (wallet_mirror.rs), и подхват при открытии получает «database is locked».
/// Закрытие видно по файлам: последнее соединение SQLite убирает за собой -wal.
fn stop(c: Ctx, d: &std::path::Path) {
    drop(c);
    for f in ["t.sqlite-wal", "ledger.sqlite-wal", "wallet_state.sqlite-wal"] {
        assert!(!d.join(f).exists(), "{f}: прежняя база ещё открыта");
    }
}

#[tokio::test]
async fn busy_at_restart_becomes_halted_until_released() {
    let d = std::env::temp_dir().join(format!("arb-dex-queue-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let busy = WalletQueueState::Busy {
        nonce: 7,
        hash: B256::repeat_byte(1),
        since: Utc::now(),
    };
    queue_store::save(&c, &busy).await;
    // Решение 497 (W1): запись очереди — без ожидания коммита; перед «перезапуском» (новое окружение) ждём коммит.
    c.journal.db().wallet().flushed().await;
    // «Перезапуск»: новое окружение на той же базе, новая очередь.
    stop(c, &d);
    let c2 = ctx(&d).await;
    let q = Nonces::default();
    q.restore(&c2).await;
    match q.state() {
        WalletQueueState::Halted { nonce, reason, .. } => {
            assert_eq!(nonce, Some(7));
            assert!(reason.contains("перезапуск"));
        }
        s => panic!("ожидалась остановка, а {s:?}"),
    }
    let free = q.release().unwrap();
    assert_eq!(free, WalletQueueState::Free);
    queue_store::save(&c2, &free).await;
    c2.journal.db().wallet().flushed().await;
    stop(c2, &d);
    let q3 = Nonces::default();
    q3.restore(&ctx(&d).await).await;
    assert_eq!(q3.state(), WalletQueueState::Free);
    assert!(q3.release().is_err(), "свободную очередь снимать нечего");
}

/// Хеши отмен из журнала инцидента 04.12.2026: «<исходная> не попала … — отмена <хеш> (nonce N, …)».
fn recorded_cancels(orig: &str, nonce: u64) -> (B256, Vec<B256>) {
    let text = include_str!("data/bsc_queue_incident_2026-12-04/channels.txt");
    let tag = format!("(nonce {nonce}, ");
    let lines = text
        .lines()
        .filter(|l| l.contains("send.tx_not_included") && l.contains(&tag) && l.contains(orig));
    let mut full = None;
    let mut out = vec![];
    for l in lines {
        let tx = l.split("| ").nth(1).unwrap().split(' ').next().unwrap();
        full = Some(tx.parse::<B256>().unwrap());
        let h = l
            .split("отмена ")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        out.push(h.parse::<B256>().unwrap());
    }
    (full.unwrap(), out)
}

/// Решение 496: хеши отмен пишутся в SQLite до отправки и переживают перезапуск; строка привязана к nonce и исходному
/// хешу; состояние очереди (таблица wallet_queue) строкой отмен не меняется. Хеши — записанные отмены nonce 5473 и
/// 7851 инцидента 04.12.2026.
#[tokio::test]
async fn cancel_hashes_survive_restart_and_bind_to_nonce() {
    use arb::venues::bsc_dex::wallet::queue_store::Cancels;
    let d = std::env::temp_dir().join(format!("arb-dex-queue-cancels-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    // База без строки — отмен нет (как до релиза).
    assert_eq!(queue_store::cancels_load(&c).await.unwrap(), None);
    let (a, a_cancels) = recorded_cancels("0xa103fc1f", 5473);
    assert_eq!(a_cancels.len(), 3);
    let busy = WalletQueueState::Busy {
        nonce: 5473,
        hash: a,
        since: Utc::now(),
    };
    queue_store::save(&c, &busy).await;
    // Решение 497 (W1): запись очереди — без ожидания коммита; перед «перезапуском» (новое окружение) ждём коммит.
    c.journal.db().wallet().flushed().await;
    for h in &a_cancels {
        queue_store::cancels_add(&c, 5473, a, *h).await.unwrap();
    }
    // Повторная запись того же хеша строку не меняет.
    queue_store::cancels_add(&c, 5473, a, a_cancels[0])
        .await
        .unwrap();
    // Решение 497 (W1): запись без ожидания — перед «перезапуском» писатель дописывает поставленное (как при выходе
    // процесса: Writer::drop дописывает канал).
    c.journal.db().wallet().flushed().await;
    // «Перезапуск»: новое окружение на той же базе.
    stop(c, &d);
    let c2 = ctx(&d).await;
    let row = queue_store::cancels_load(&c2).await.unwrap();
    // Решение 497 (Q2): строка прежнего вида (cancels_add без подписанной отмены) — raw и prior пусты: подачи после
    // перезапуска нет, как до релиза. Записи RLP настоящей отмены в данных нет.
    assert!(
        row.as_ref()
            .is_some_and(|r| r.raw.is_none() && r.prior.is_empty())
    );
    assert_eq!(Cancels::of(row.clone(), 5473, a), a_cancels);
    assert!(
        Cancels::of(row, 5474, a).is_empty(),
        "строка прошлого nonce не используется"
    );
    // Состояние очереди читается как раньше: «ждёт итога» после перезапуска — остановлена с тем же nonce и хешем.
    let q = Nonces::default();
    q.restore(&c2).await;
    assert!(
        matches!(q.state(), WalletQueueState::Halted { nonce: Some(5473), hash: Some(h), .. } if h == a)
    );
    // Отмена другой транзакции (nonce 7851) — строка начинается заново.
    let (b, b_cancels) = recorded_cancels("0x70450e5d", 7851);
    queue_store::cancels_add(&c2, 7851, b, b_cancels[0])
        .await
        .unwrap();
    let row = queue_store::cancels_load(&c2).await.unwrap().unwrap();
    assert_eq!(
        (row.nonce, row.hash, row.cancels.clone()),
        (7851, b, vec![b_cancels[0]])
    );
}

/// Решение 497 (S1, W2): строка попыток до отправки — блок отправки, сделка, запрос и «чем найти» — переживает
/// «перезапуск» (настоящая SQLite). Хеш и nonce — продажа инцидента 04.12 (0xa103fc1f…, nonce 5473,
/// tests/data/bsc_queue_incident_2026-12-04/txs.jsonl); блок 137460756 — блок отмены из той же записи (блока отправки в
/// записи нет — в тесте это только число для проверки записи); запрос и «чем найти» — строки, их содержимое здесь не
/// разбирается. Отмена, дописанная после, сохраняет поля.
#[tokio::test]
async fn intent_row_survives_restart() {
    let d = std::env::temp_dir().join(format!("arb-dex-intent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let key = c.wallet().unwrap().queue_key;
    let sale: B256 = "0xa103fc1ffdf2738599c551e99c027a0037b39955e87800803cb494e5042cfe6f"
        .parse()
        .unwrap();
    let cancel: B256 = "0x857881d937c15a8ef883daea1c5bc60e2b396ce7285aaad21765d8ea5466adab"
        .parse()
        .unwrap();
    queue_store::intent_at(
        &c,
        &key,
        (5473, sale, 137460756),
        (Some("d1".into()), Some("{}".into()), Some("{}".into())),
    );
    queue_store::cancels_add(&c, 5473, sale, cancel)
        .await
        .unwrap();
    c.journal.db().wallet().flushed().await;
    stop(c, &d);
    let c2 = ctx(&d).await;
    let row = queue_store::cancels_load(&c2).await.unwrap().unwrap();
    assert_eq!(
        (row.nonce, row.hash, row.first_block),
        (5473, sale, Some(137460756))
    );
    assert_eq!(row.deal.as_deref(), Some("d1"));
    assert_eq!(row.cancels, vec![cancel]);
}

/// Аудит 3C (C1, C2, C6) на настоящей SQLite и записанных хешах инцидента 04.12 (nonce 5473 и 7851): строка отмен
/// зеркалируется в ledger.sqlite в прежнем месте и формате (для отката на 238606c5); строка, изменённая в ledger.sqlite
/// позже (старой сборкой после отката), подхватывается новой сборкой при запуске.
#[tokio::test]
async fn ledger_mirror_and_pickup_after_rollback() {
    let d = std::env::temp_dir().join(format!("arb-dex-mirror-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let key = c.wallet().unwrap().queue_key;
    let (a, a_cancels) = recorded_cancels("0xa103fc1f", 5473);
    for h in &a_cancels {
        queue_store::cancels_add(&c, 5473, a, *h).await.unwrap();
    }
    c.journal.db().wallet().flushed().await;
    c.journal.db().ledger().write(|_| Ok(())).await.unwrap();
    let ledger = d.join("ledger.sqlite");
    let read = |p: &std::path::Path, k: &str| -> Option<String> {
        let l = rusqlite::Connection::open(p).unwrap();
        l.query_row(
            "SELECT body FROM core_state WHERE kind = 'wallet_queue_cancels' AND id = ?1",
            [k],
            |r| r.get(0),
        )
        .ok()
    };
    let mine = queue_store::cancels_load(&c).await.unwrap().unwrap();
    let mirrored = read(&ledger, &key).expect("строка отмен зеркалирована в ledger.sqlite");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&mirrored).unwrap(),
        serde_json::to_value(&mine).unwrap()
    );
    stop(c, &d);
    // «Старая сборка после отката» меняет строку в ledger.sqlite: отмена другой транзакции (nonce 7851).
    let (b, b_cancels) = recorded_cancels("0x70450e5d", 7851);
    let mut v = serde_json::to_value(&mine).unwrap();
    v["nonce"] = serde_json::json!(7851);
    v["hash"] = serde_json::json!(b);
    v["cancels"] = serde_json::json!([b_cancels[0]]);
    {
        let l = rusqlite::Connection::open(&ledger).unwrap();
        l.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        l.execute(
            "UPDATE core_state SET body = ?1, updated_at = ?2 WHERE kind = 'wallet_queue_cancels' AND id = ?3",
            rusqlite::params![v.to_string(), Utc::now().to_rfc3339(), key],
        )
        .unwrap();
    }
    let c2 = ctx(&d).await;
    let row = queue_store::cancels_load(&c2).await.unwrap().unwrap();
    assert_eq!(
        (row.nonce, row.hash, row.cancels.clone()),
        (7851, b, vec![b_cancels[0]])
    );
}

/// Аудит 4 (N2, N6) на настоящей SQLite и записанных хешах (nonce 5473): строку, которую старая сборка после отката
/// удалила из ledger.sqlite, новая сборка при запуске удаляет и у себя; строку, которую старая сборка создала с копией
/// старого времени изменения (вид *_rejected, tip_variants/store.rs@238606c5) и формата «…Z», — переносит, а не
/// удаляет. Тело строки *_rejected здесь — строка-метка, его содержимое не разбирается.
#[tokio::test]
async fn rollback_deletions_and_old_rows_are_picked_up() {
    let d = std::env::temp_dir().join(format!("arb-dex-mirror-del-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let key = c.wallet().unwrap().queue_key;
    let (a, a_cancels) = recorded_cancels("0xa103fc1f", 5473);
    queue_store::cancels_add(&c, 5473, a, a_cancels[0])
        .await
        .unwrap();
    let db = c.journal.db().clone();
    db.wallet().flushed().await;
    db.ledger().write(|_| Ok(())).await.unwrap();
    // Проход зеркала после подтверждения записывает отметку «записано».
    db.wallet().flushed().await;
    db.ledger().write(|_| Ok(())).await.unwrap();
    drop(db);
    stop(c, &d);
    let ledger = d.join("ledger.sqlite");
    {
        let l = rusqlite::Connection::open(&ledger).unwrap();
        l.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        l.execute(
            "DELETE FROM core_state WHERE kind = 'wallet_queue_cancels' AND id = ?1",
            [&key],
        )
        .unwrap();
        l.execute(
            "INSERT INTO core_state (kind, id, body, updated_at) VALUES ('channel_swap_preintent_rejected', 'n5473', 'метка', '2026-12-04T22:40:33.805Z')",
            [],
        )
        .unwrap();
    }
    let c2 = ctx(&d).await;
    assert_eq!(
        queue_store::cancels_load(&c2).await.unwrap(),
        None,
        "удаление старой сборки подхвачено"
    );
    let w = rusqlite::Connection::open(d.join("wallet_state.sqlite")).unwrap();
    let body: String = w
        .query_row(
            "SELECT body FROM core_state WHERE kind = 'channel_swap_preintent_rejected' AND id = 'n5473'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(body, "метка");
}

/// Аудит 5 (W1, W2) на настоящей SQLite: надгробие старше строки ledger.sqlite (строку пересоздала старая сборка после
/// отката) строку не удаляет — она переносится; надгробие новее строки — строка удаляется из ledger.sqlite. Время —
/// из записи инцидента 04.12 (сделка DOS 22:40:33.805), тела строк — строки-метки.
#[tokio::test]
async fn tombstone_older_than_row_keeps_live_row() {
    let d = std::env::temp_dir().join(format!("arb-dex-tomb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    c.journal.db().wallet().flushed().await;
    c.journal.db().ledger().write(|_| Ok(())).await.unwrap();
    stop(c, &d);
    let open = |p: std::path::PathBuf| {
        let x = rusqlite::Connection::open(p).unwrap();
        x.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        x
    };
    {
        let w = open(d.join("wallet_state.sqlite"));
        w.execute(
            "INSERT INTO meta (key, value) VALUES ('del:c:channel_swap_nonce_owner:n1', '2026-12-04T22:00:00Z'),
             ('del:c:channel_swap_nonce_owner:n2', '2026-12-04T23:00:00+00:00')",
            [],
        )
        .unwrap();
        let l = open(d.join("ledger.sqlite"));
        l.execute(
            "INSERT INTO core_state (kind, id, body, updated_at) VALUES
             ('channel_swap_nonce_owner', 'n1', 'живая', '2026-12-04T22:40:33.805Z'),
             ('channel_swap_nonce_owner', 'n2', 'удалённая', '2026-12-04T22:40:33.805Z')",
            [],
        )
        .unwrap();
    }
    let c2 = ctx(&d).await;
    let db = c2.journal.db().clone();
    db.wallet().flushed().await;
    db.ledger().write(|_| Ok(())).await.unwrap();
    let w = open(d.join("wallet_state.sqlite"));
    let mine: Vec<String> = w
        .prepare("SELECT id FROM core_state WHERE kind = 'channel_swap_nonce_owner' ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(mine, vec!["n1".to_string()]);
    let l = open(d.join("ledger.sqlite"));
    let left: Vec<String> = l
        .prepare("SELECT id FROM core_state WHERE kind = 'channel_swap_nonce_owner' ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(
        left,
        vec!["n1".to_string()],
        "строка с надгробием новее неё удалена из ledger.sqlite"
    );
    // W2: надгробие n1 снято при переносе; n2 — после выполненного удаления (следующий проход зеркала).
    db.wallet().flushed().await;
    // Проход зеркала идёт после задания: второе ожидание — после прохода, снявшего надгробие.
    db.wallet().flushed().await;
    let tombs: i64 = w
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key LIKE 'del:c:channel_swap_nonce_owner:%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tombs, 0);
}
