//! Файл: main.rs
//! Что делает: запуск системы — разбор аргументов, база, настройки, журнал, секреты,
//! уведомления (и приём кнопок Telegram), шлюз, ядро и веб-сервер интерфейса (с раздачей собранного интерфейса, если задан --ui-dir).
//! Кто вызывает: операционная система (запуск программы).
//! От чего зависит: все модули. Адаптеры площадок (биржи; площадки DEX сетей — из настроек, решение 531)
//! регистрируются здесь.
//! Настройки: свои — нет; аргументы запуска — cli.rs. Распределитель памяти — mimalloc (см. GLOBAL).

use std::process::ExitCode;

#[cfg(target_os = "linux")]
mod decimal_panic;

use tokio::sync::broadcast;

use arb::api::state::AppState;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::secrets::Vault;
use arb::settings::live::Watch;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::{Journal, Level};

/// Распределитель памяти — mimalloc (https://github.com/microsoft/mimalloc, crate mimalloc: «#[global_allocator]
/// static GLOBAL: MiMalloc = MiMalloc;»). Бинарь для Linux — статический musl (.github/workflows/linux.yml), а malloc musl
/// держит одну общую блокировку на все потоки: на живом 03.11 с MEXC профиль perf — 64 % процессора в спин-блокировке
/// futex (__lock/__unlock musl) и 54 % времени в ядре, 24 потока tokio на 70–100 %. mimalloc — свои кучи на поток, общей
/// блокировки на каждое выделение нет.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Имя файла базы в папке данных.
const DB_FILE: &str = "arb.sqlite";

fn main() -> ExitCode { arb::runtime::run(start()) } // среда со стеком решения 671 — runtime.rs
async fn start() -> ExitCode {
    // Решение 579 (§11 проекта, Р5-Б2): сборка записи (фича rec579 — адрес кошелька без ключа) ботом не запускается.
    if cfg!(feature = "rec579") {
        eprintln!("сборка записи rec579: бот из неё не запускается (только tests/rec579.rs)");
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "linux")]
    decimal_panic::install();
    tracing_subscriber::fmt::init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Собирает и запускает все компоненты.
/// Ошибки: неверные аргументы, нет доступа к папке данных, база, занят адрес.
async fn run() -> Result<(), String> {
    let args = arb::cli::parse(std::env::args().skip(1))?;
    std::fs::create_dir_all(&args.data_dir)
        .map_err(|e| format!("Папка данных {:?}: {e}", args.data_dir))?;
    let db = Db::open(&args.data_dir.join(DB_FILE)).map_err(|e| e.to_string())?;
    // Решение 531 (решение 517 п. 3): файл базы создан сейчас — метка новой базы (storage/base_mark.rs). Старая база
    // (живая база BSC) метки не получает никогда: записи без сети в ней — bsc (решение 516 п. 9).
    if db.fresh() {
        db.mark_new_base().map_err(|e| e.to_string())?;
    }

    let (changes, _) = broadcast::channel(args.live_buffer);
    let (journal_live, _) = broadcast::channel(args.live_buffer);
    let journal = Journal::new(db.clone(), journal_live.clone());
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .map_err(|e| e.to_string())?;
    // Решение 353: учёт ядра — свой файл ledger.sqlite (Db::open); перенесённое из основной базы — в журнал.
    let moved = db.ledger().moved();
    if moved > 0 {
        let m = format!(
            "Учёт ядра (сделки, переводы, итог дня, очередь кошелька DEX) перенесён в свой файл {}: {moved} строк",
            arb::storage::ledger_db::LEDGER_FILE
        );
        let _ = journal
            .write(Level::Info, "storage.ledger", None, m, None)
            .await;
    }
    // Решения 341, 353: пределы записи хранилища (длина очереди и пачки журнала, synchronous учёта ядра) — до первых записей
    // адаптеров и до загрузки сделок ядром; дальше — на лету (storage/write_modes.rs).
    arb::storage::write_modes::apply(&journal, &db, &settings);
    tokio::spawn(arb::storage::write_modes::run(
        journal.clone(),
        db.clone(),
        settings.clone(),
        Watch::new(changes.subscribe(), arb::storage::write_modes::names()),
    ));
    let vault = Vault::locked(arb::secrets::file::path_in(&args.data_dir));
    // Редиректы выключены (gateway/http_bind.rs builder — одно место для всех клиентов, решение 178).
    let http = arb::gateway::http_bind::builder()
        .build()
        .map_err(|e| e.to_string())?;
    let notifier = Notifier {
        http: http.clone(),
        settings: settings.clone(),
        vault: vault.clone(),
        journal: journal.clone(),
    };

    // Изменения настроек — в журнал и в Telegram (если событие включено).
    tokio::spawn(arb::notify::settings_watch::run(
        Watch::new(changes.subscribe(), vec![]),
        notifier.clone(),
    ));

    // Адаптеры площадок: создаются здесь и регистрируются в шлюзе; ядро видит их только через шлюз.
    let registry = Registry::new();
    let raw = arb::storage::raw_log::RawLog::start(args.data_dir.clone(), settings.clone());
    // Уборка сырого журнала по сроку raw.keep_days (решение владельца 03.12.2026): своя задача, запись не ждёт.
    arb::storage::raw_clean::start(&raw, settings.clone(), journal.clone());
    // Счётчики сырого журнала (потери по площадке и виду, постановка ответов узла) — для экрана «Журнал».
    raw.install();
    let bingx_ctx = arb::venues::bingx::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::bingx::Bingx::new(
            bingx_ctx,
        )))
        .await;
    // Биржа MEXC (решение 107): тот же контракт, свои настройки venue.* [mexc] и секреты mexc.*.
    let mexc_ctx = arb::venues::mexc::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::mexc::Mexc::new(mexc_ctx)))
        .await;
    // Биржа Gate (решение 135): тот же контракт, свои настройки venue.* [gate] и секреты gate.*.
    let gate_ctx = arb::venues::gate::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::gate::Gate::new(gate_ctx)))
        .await;
    // Биржа Bybit (решение 136): API V5, только спот; свои настройки venue.* [bybit] и секреты bybit.*.
    let bybit_ctx = arb::venues::bybit::ctx::Ctx::new(
        settings.clone(),
        vault.clone(),
        http.clone(),
        journal.clone(),
        raw.clone(),
    );
    registry
        .register(std::sync::Arc::new(arb::venues::bybit::Bybit::new(
            bybit_ctx,
        )))
        .await;
    // Биржа KuCoin (решение 137): тот же контракт, свои настройки venue.* [kucoin] и секреты kucoin.*.
    let kucoin_ctx = arb::venues::kucoin::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::kucoin::Kucoin::new(
            kucoin_ctx,
        )))
        .await;
    // Биржа Binance (решение 160): спот API и Wallet SAPI; свои настройки venue.* [binance] и секреты binance.*.
    let binance_ctx = arb::venues::binance::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::binance::Binance::new(
            binance_ctx,
        )))
        .await;
    // Биржа Bitget (решение 162): Classic API v2, только спот; свои настройки venue.* [bitget] и секреты bitget.*.
    let bitget_ctx = arb::venues::bitget::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::bitget::Bitget::new(
            bitget_ctx,
        )))
        .await;
    // Биржа XT.com (решение 167): спот API v4; свои настройки venue.* [xt] и секреты xt.*.
    let xt_ctx = arb::venues::xt::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::xt::Xt::new(xt_ctx)))
        .await;
    // Биржа OKX (решение 161): API v5, только спот; свои настройки venue.* [okx] и секреты okx.*.
    let okx_ctx = arb::venues::okx::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::okx::Okx::new(okx_ctx)))
        .await;
    // Биржа Poloniex (решение 169): Spot API, только спот; свои настройки venue.* [poloniex] и секреты poloniex.*.
    let poloniex_ctx = arb::venues::poloniex::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::poloniex::Poloniex::new(
            poloniex_ctx,
        )))
        .await;
    // Биржа Phemex (решение 168): только спот; свои настройки venue.* [phemex] и секреты phemex.*.
    let phemex_ctx = arb::venues::phemex::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::phemex::Phemex::new(
            phemex_ctx,
        )))
        .await;
    // Биржа Kraken (решение 172): спот REST /0 + Funding (Beta) + WebSocket v2, только спот; свои настройки venue.*
    // [kraken] и секреты kraken.*; подписанные запросы ключа — по одному (nonce).
    let kraken_ctx = arb::venues::kraken::ctx::Ctx::new(
        settings.clone(),
        vault.clone(),
        http.clone(),
        journal.clone(),
        raw.clone(),
    );
    registry
        .register(std::sync::Arc::new(arb::venues::kraken::Kraken::new(
            kraken_ctx,
        )))
        .await;
    // Биржа CoinEx (решение 170): API v2, только спот; свои настройки venue.* [coinex] и секреты coinex.*.
    let coinex_ctx = arb::venues::coinex::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::coinex::CoinEx::new(
            coinex_ctx,
        )))
        .await;
    // Биржа HTX (решение 171): спот API v1/v2, только спот; свои настройки venue.* [htx] и секреты htx.*.
    let htx_ctx = arb::venues::htx::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: raw.clone(),
    };
    registry
        .register(std::sync::Arc::new(arb::venues::htx::Htx::new(htx_ctx)))
        .await;
    // Площадки DEX (решение 91: сигналы, цены и подбор размера — с нашего узла и математики пулов; исполнение свопа —
    // собственный сборщик или, по exec.via_kyber, агрегатор KyberSwap внутри адаптера). Решение 531 (шаг 6 плана сетей):
    // состав — только из настроек (dex_venues.rs compose): обязательной площадки нет; старая база (без метки новой
    // базы) — bsc_dex первой и dex.venues сверх неё, как раньше; новая — dex.venues целиком (например только base_dex).
    // Ошибочная запись пропускается с причиной в журнале venue.dex_venues.
    let dex_ids =
        arb::venues::bsc_dex::dex_venues::compose(&settings, &registry, &journal).await;
    if let Some((&first, rest)) = dex_ids.split_first() {
        let dex_ctx = arb::venues::bsc_dex::ctx::Ctx {
            settings: settings.clone(),
            vault: vault.clone(),
            http: http.clone(),
            journal: journal.clone(),
            raw,
            pace: Default::default(),
            failover: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            place: arb::venues::bsc_dex::ctx::Place {
                id: first,
                all: dex_ids,
            },
            chains: Default::default(),
            account: None,
            index: Default::default(),
        };
        // Окружения остальных площадок DEX — до передачи dex_ctx адаптеру первой.
        let more_dex: Vec<_> = rest
            .iter()
            .copied()
            .map(|id| dex_ctx.for_place(id))
            .collect();
        // Ревью t235 (решение 461): ячейка chainId (dex.evm_chain_id) каждой площадки DEX — при старте (ctx_chain.rs);
        // дальше её перечитывает рассылка изменений настроек.
        let _ = dex_ctx.chain_id();
        for c in &more_dex {
            let _ = c.chain_id();
        }
        // Решение 132, пункт 5: перенос прежнего единственного кошелька — один раз, после разблокировки секретов
        // (api/secrets.rs): кошелёк «BingX» с тем же секретом, исполнитель — значение exec.executor_address [bsc_dex],
        // строки маппинга bingx и «пробы». Деньги не переводятся. Решение 531: только старая база — прежний кошелёк
        // был кошельком площадки записей без сети (bsc_dex); в новой базе переносить нечего.
        if settings.legacy_base() {
            settings
                .accounts()
                .configure_legacy(arb::settings::accounts::migrate::LegacyCfg {
                    name: "BingX".into(),
                    secret: arb::venues::bsc_dex::ctx::SECRET_WALLET_KEY.into(),
                    queue_key: arb::venues::bsc_dex::ctx::BSC_ID.into(),
                    executor_setting: "exec.executor_address".into(),
                    executor_scope: arb::settings::scope::Scope::Venue(
                        arb::venues::bsc_dex::ctx::BSC_ID.into(),
                    ),
                    rows: vec![
                        arb::venues::bingx::ctx::ID.into(),
                        arb::settings::accounts::ROW_PROBE.into(),
                    ],
                });
        }
        let dex = arb::venues::bsc_dex::BscDex::new(dex_ctx);
        // Изменение промежуточных монет (решение 52) — пересборка подписки DEX на лету.
        dex.watch_settings(changes.subscribe());
        registry.register(std::sync::Arc::new(dex)).await;
        // Решение 435 (433-к): остальные площадки DEX — тот же адаптер со своим id; занятые id отсеяны в compose.
        for ctx in more_dex {
            let more = arb::venues::bsc_dex::BscDex::new(ctx);
            more.watch_settings(changes.subscribe());
            registry.register(std::sync::Arc::new(more)).await;
        }
    }

    // Ядро: работает с площадками только через шлюз; интерфейс читает его состояние через AppState.core.
    let core = arb::core::Core::start(arb::core::deps::Deps {
        gw: registry.clone(),
        settings: settings.clone(),
        journal: journal.clone(),
        notifier: notifier.clone(),
        db: db.clone(),
        changes: changes.clone(),
        buffer: args.live_buffer,
        data_dir: args.data_dir.clone(),
    })
    .await;
    // Решение 356: Ctrl+C / SIGTERM — сразу «Стоп» новых входов, уведомления — с пределом notify.stop_wait_ms, журнал —
    // до границы на момент сигнала, затем выход (core/shutdown.rs). До запуска ядра — как раньше (сигнал завершает сразу).
    arb::core::shutdown::install(core.clone());

    // Кнопки и команды Telegram → команды ядру (Core::command, решения 156, 157). wake — сигнал «секреты
    // изменились» от api/secrets.rs: приём начинает заново с актуальным токеном.
    let secrets_wake = std::sync::Arc::new(tokio::sync::Notify::new());
    // Память дубля «Ручного управления» — общая у отправки (mirror.rs) и приёма нажатий (updates.rs).
    let mirror_state = arb::notify::mirror_state::Shared::default();
    // Решение 176: память экранов чата «Управление» — общая у приёма нажатий и лайв-обновления (notify/ctl/live.rs).
    let ctl_state = arb::notify::ctl::sessions::Shared::default();
    tokio::spawn(arb::notify::ctl::live::run(
        arb::notify::ctl::live::Live {
            http: http.clone(),
            settings: settings.clone(),
            vault: vault.clone(),
            core: core.clone(),
            mirror: mirror_state.clone(),
            ctl: ctl_state.clone(),
        },
        Watch::new(changes.subscribe(), vec!["notify.".to_string()]),
    ));
    tokio::spawn(arb::notify::mirror::run(
        arb::notify::mirror::Mirror {
            core: core.clone(),
            notifier: notifier.clone(),
            state: mirror_state.clone(),
            db: db.clone(),
        },
        Watch::new(
            changes.subscribe(),
            arb::notify::updates::WATCH_PREFIXES
                .iter()
                .map(|p| p.to_string())
                .collect(),
        ),
    ));
    tokio::spawn(arb::notify::duty::run(core.clone(), notifier.clone()));
    tokio::spawn(arb::notify::daily::run(
        core.clone(),
        http.clone(),
        vault.clone(),
    ));
    tokio::spawn(arb::notify::updates::run(
        arb::notify::updates::Updates {
            http: http.clone(),
            settings: settings.clone(),
            vault: vault.clone(),
            journal: journal.clone(),
            core: core.clone(),
            state: mirror_state,
            ctl: ctl_state,
            wake: secrets_wake.clone(),
        },
        Watch::new(
            changes.subscribe(),
            arb::notify::updates::WATCH_PREFIXES
                .iter()
                .map(|p| p.to_string())
                .collect(),
        ),
    ));

    let state = AppState {
        db,
        settings,
        journal: journal.clone(),
        registry,
        vault,
        notifier: notifier.clone(),
        http,
        changes,
        journal_live,
        core,
        secrets_wake,
    };
    let guard = arb::api::guard::Guard::new(&args.listen.to_string(), &args.allow_origins);
    let listener = tokio::net::TcpListener::bind(args.listen)
        .await
        .map_err(|e| format!("Не удалось занять адрес {}: {e}", args.listen))?;

    let mut started = match &args.ui_dir {
        Some(_) => format!("Система запущена, интерфейс: http://{}", args.listen),
        None => format!(
            "Система запущена без раздачи интерфейса (--ui-dir не задан), API: http://{}",
            args.listen
        ),
    };
    if let Some(commit) = option_env!("GITHUB_SHA") {
        started.push_str(" · Git ");
        started.push_str(commit);
    }
    tracing::info!("{started}");
    let _ = journal
        .write(Level::Info, "system.started", None, started.clone(), None)
        .await;
    notifier.send("system.started", None, &started).await;

    arb::api::server::serve(listener, state, guard, args.ui_dir)
        .await
        .map_err(|e| format!("Веб-сервер остановился: {e}"))
}
