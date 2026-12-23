//! Файл: api/server.rs
//! Что делает: маршруты веб-сервера и его запуск; если задан --ui-dir — ещё и раздача
//! собранного интерфейса (api/static_ui.rs).
//! Кто вызывает: main.rs.
//! От чего зависит: axum, api/*.
//! Настройки: адрес прослушивания и папка интерфейса — аргументы запуска --listen и --ui-dir
//! (нужны до загрузки настроек).
//!
//! Авторизация доступа к веб-серверу — открытый вопрос (ARCHITECTURE.md, «Открытые вопросы»).
//! До решения запускать только на локальном адресе ПК (например 127.0.0.1).

use std::path::PathBuf;

use axum::Router;
use axum::routing::{any, get, post, put};
use tokio::net::TcpListener;

use super::guard::{self, Guard};
use super::state::AppState;
use super::{
    allowances, balances, borrower, cash_transfer, check, coins, control, core_api, delist, deposit_hold, dex, dex_dry,
    dex_executor, dex_graph, dex_key, episodes, first_run, journal, pool_cond_stat, raw_log,
    report, route_funds, rules, rules_meta, secrets, settings, settings_io, static_ui, tip_share, uncapped,
    venues, wallet_queue, wallets, wallets_dex, wallets_list, windows, ws,
};

/// Собирает все маршруты API и, если задана папка, раздачу интерфейса — всё под защитой
/// Host/Origin (api/guard.rs).
/// Принимает: состояние, защиту, папку собранного интерфейса (None — только API).
pub fn router(state: AppState, guard: Guard, ui_dir: Option<PathBuf>) -> Router {
    let api = Router::new()
        .route("/api/settings/schema", get(settings::schema))
        .route("/api/settings", get(settings::values).put(settings::set))
        .route("/api/settings/history", get(settings::history))
        .route("/api/settings/export", get(settings_io::export))
        .route("/api/settings/import", post(settings_io::import))
        .route("/api/first-run", get(first_run::table))
        .route("/api/rules", get(rules::list).post(rules::create))
        .route("/api/rules/meta", get(rules_meta::meta))
        .route("/api/rules/history", get(rules::history))
        .route("/api/raw-log", get(raw_log::state))
        .route("/api/rules/{id}", put(rules::update))
        .route("/api/venues", get(venues::list))
        .route("/api/balances", get(balances::list))
        .route("/api/balances/{id}", get(balances::venue))
        .route("/api/venues/kinds", get(venues::kinds))
        .route("/api/venues/{id}/dex-families", get(dex::families))
        .route("/api/venues/{id}/pool-directory", get(dex::directory))
        .route("/api/venues/{id}/dex-cycles", get(dex::cycles))
        .route("/api/venues/{id}/dex-universe", get(super::dex_universe::state))
        .route("/api/check/lenders/{id}", post(super::dex_universe::lenders))
        .route("/api/venues/{id}/proceeds", get(super::proceeds::get))
        .route("/api/venues/{id}/proceeds/convert", post(super::proceeds::convert))
        .route("/api/venues/{id}/proceeds/resume", post(super::proceeds::resume))
        .route("/api/venues/{id}/dex-key-suffix", get(dex_key::suffix))
        .route("/api/venues/{id}/dex-graph", get(dex_graph::state))
        .route(
            "/api/venues/{id}/dex-graph/rebuild",
            post(dex_graph::rebuild),
        )
        .route("/api/venues/{id}/tip-share", get(tip_share::state))
        .route("/api/venues/{id}/tip-share/reset", post(tip_share::reset))
        .route("/api/route_funds", get(route_funds::list))
        .route("/api/route_funds/release", post(route_funds::release))
        .route(
            "/api/venues/{id}/pool-cond-stat",
            get(pool_cond_stat::state),
        )
        .route(
            "/api/venues/{id}/pool-cond-stat/reset",
            post(pool_cond_stat::reset),
        )
        .route(
            "/api/venues/{id}/dexalot/check-key",
            post(dex::dexalot_check_key),
        )
        .route(
            "/api/venues/{id}/sources/{source}/quote",
            post(dex::source_quote),
        )
        .route(
            "/api/wallets/{wallet}/tokenlon/{venue}/quote",
            post(dex::tokenlon_quote),
        )
        .route(
            "/api/venues/{id}/{source}/quote",
            post(dex::legacy_source_quote),
        )
        .route("/api/dex/dry-swap", post(dex_dry::dry_swap))
        .route("/api/dex/dry-cycle", post(dex_dry::dry_cycle))
        .route("/api/venues/{id}/executor/quote", get(dex_executor::quote))
        .route("/api/venues/{id}/executor/deploy", post(dex_executor::deploy))
        .route("/api/venues/{id}/allowances", get(allowances::list))
        .route("/api/venues/{id}/allowances/revoke", get(allowances::quote).post(allowances::revoke))
        .route("/api/venues/{id}/borrower/quote", get(borrower::quote))
        .route("/api/venues/{id}/borrower/deploy", post(borrower::deploy))
        .route("/api/check/borrower/{id}", post(borrower::check))
        .route("/api/wallets/{id}/borrower", put(borrower::set))
        .route("/api/channels/{venue}", get(dex::channels))
        .route("/api/wallet-queue/{venue}", get(wallet_queue::get))
        .route(
            "/api/wallet-queue/{venue}/release",
            post(wallet_queue::release),
        )
        .route("/api/coins", get(coins::list))
        .route("/api/coins/recheck", post(coins::recheck))
        .route("/api/coins/deposit-hold/reset", post(deposit_hold::reset))
        .route("/api/coins/ticker-splits", get(coins::ticker_splits))
        .route("/api/coins/presell-cuts", get(coins::presell_cuts))
        .route("/api/coins/names", get(coins::names))
        .route("/api/coins/{address}", get(coins::one))
        .route("/api/manual", get(control::manual))
        .route("/api/manual/command", post(control::command))
        .route("/api/manual/sale-preview", post(control::sale_preview))
        .route("/api/gas-stats", get(control::gas_stats))
        .route("/api/spreads", get(core_api::spreads))
        .route("/api/spreads/no_price", get(core_api::no_price_summary))
        .route("/api/candidates", get(core_api::candidates))
        .route("/api/report/results.xlsx", get(report::results))
        .route("/api/report/missed.xlsx", get(report::missed))
        .route("/api/delistings", get(delist::list))
        .route("/api/deals", get(core_api::deals))
        .route("/api/dry", get(core_api::dry))
        .route("/api/transits", get(core_api::transits))
        .route(
            "/api/control",
            get(core_api::control).post(core_api::set_mode),
        )
        .route("/api/control/chain/{id}", post(core_api::set_chain))
        .route(
            "/api/control/venue/{id}/resume",
            post(core_api::resume_venue),
        )
        .route(
            "/api/control/wallet/{id}/resume",
            post(core_api::resume_wallet),
        )
        .route(
            "/api/control/quarantine/{id}/release",
            post(core_api::release),
        )
        .route(
            "/api/control/daily-limit/reset",
            post(core_api::reset_daily_limit),
        )
        .route(
            "/api/control/venue/{id}/daily-limit/reset",
            post(core_api::reset_venue_daily_limit),
        )
        .route("/api/episodes", get(episodes::list))
        .route("/api/episodes/{id}", get(episodes::get))
        .route("/api/episodes/{id}/file", get(episodes::file))
        .route("/api/signal_log", get(super::signal_log::status))
        .route("/api/windows", get(windows::list))
        .route("/api/windows/{id}", get(windows::get))
        .route("/api/windows/{id}/file", get(windows::file))
        .route("/api/uncapped", get(uncapped::list))
        .route("/api/uncapped/summary", get(uncapped::summary))
        .route("/api/uncapped/deals", get(uncapped::deals))
        .route("/api/uncapped/deal/{id}", get(uncapped::deal))
        .route("/api/uncapped/{id}", get(uncapped::get))
        .route("/api/journal", get(journal::list))
        .route("/api/wallets", get(wallets::list).post(wallets::add))
        .route("/api/wallets/map", put(wallets::map))
        .route("/api/wallets/map/{row}/list", get(wallets_list::get).put(wallets_list::put))
        .route("/api/wallets/history", get(wallets::history))
        .route(
            "/api/wallets/{id}",
            axum::routing::patch(wallets::rename).delete(wallets::remove),
        )
        .route("/api/wallets/{id}/balances", get(wallets_dex::balances))
        .route("/api/wallets/{id}/executor", put(wallets_dex::set_executor))
        .route("/api/check/wallet/{id}", post(wallets_dex::check))
        .route("/api/notify/queue", get(super::notify_queue::get))
        .route("/api/gas-buy", get(super::gas_buy::list))
        .route("/api/manual/gas", get(super::manual_gas::get))
        // Решение 521: кнопки, остановленные коридором цены биржи, и показанные убытки «Продать по рынку».
        .route("/api/manual/sell-band", get(super::sell_band::get))
        .route("/api/gas-buy/plan", get(super::gas_buy::plan))
        .route("/api/check/telegram", post(check::telegram))
        .route("/api/check/telegram/{role}", post(check::telegram_role))
        .route("/api/usdt-transfer/sources", get(cash_transfer::sources))
        .route("/api/usdt-transfer/quote", post(cash_transfer::quote))
        .route("/api/check/venue/{id}", post(check::venue))
        .route("/api/check/channel/{venue}/{id}", post(check::channel))
        .route("/api/check/executor/{venue}", post(check::executor))
        .route("/api/secrets/known", get(secrets::known))
        .route("/api/secrets/status", get(secrets::status))
        .route("/api/secrets/create", post(secrets::create))
        .route("/api/secrets/unlock", post(secrets::unlock))
        .route("/api/secrets/lock", post(secrets::lock))
        .route("/api/secrets/password", post(secrets::password))
        .route(
            "/api/secrets/{name}",
            put(secrets::put).delete(secrets::delete),
        )
        .route("/api/ws", get(ws::upgrade))
        // Неизвестный адрес API — 404 с причиной, а не страница интерфейса.
        .route("/api/{*rest}", any(static_ui::api_not_found))
        .with_state(state);
    let app = match ui_dir {
        Some(dir) => api.fallback_service(static_ui::service(&dir)),
        None => api,
    };
    // Решение 145: сжатие ответов (gzip) — интерфейс ходит через SSH-туннель, а ответы большие (/api/coins ~14 МБ,
    // справочник пулов ~3,4 МБ): без сжатия они занимали туннель десятки секунд, и все остальные запросы ждали за ними.
    // Сжимается только то, что браузер просит (Accept-Encoding); поток /api/ws не затрагивается.
    app.layer(axum::middleware::from_fn_with_state(guard, guard::check))
        .layer(tower_http::compression::CompressionLayer::new())
}

/// Запускает сервер и работает до остановки процесса.
/// Принимает: открытый слушатель, состояние, защиту, папку интерфейса (None — только API).
/// Ошибки: сбой сервера.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    guard: Guard,
    ui_dir: Option<PathBuf>,
) -> std::io::Result<()> {
    axum::serve(listener, router(state, guard, ui_dir)).await
}
