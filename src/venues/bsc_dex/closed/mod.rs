//! Файл: venues/bsc_dex/closed/mod.rs
//! Что делает: решения 627, 670 — закрытая отправка обменов Ethereum: обмен уходит строителям блоков бандлом на точный блок
//! (eth_sendBundle, blockNumber). Откат в блок не попадает, до блока обмен чужим не виден; не вошёл — nonce свободен без
//! отмены. Строители — отдельный список (builders.rs), а не каналы send/channels.rs: выбор каналов сделки, отмены и вывода
//! их не видит. Готового строителя нет — обмена нет: открытым каналом Ethereum он не уходит никогда. Решение 730: разрешение перед обменом —
//! тоже строителям (approval.rs).
//! Кто вызывает: exec/trade.rs (выбор пути, повтор продажи), exec/txs.rs (подписанные котировки, разрешения), exec/leg_min.rs (минимумы и чаевые), exec/{swap_send, executor/trade, cycle_exec, cycle_flash_send}.rs (отправка), venue.rs (список, проверка, стоп монеты),
//! resolve_single.rs, wallet/{auto_release, queue_watch}.rs (невход после перезапуска).
//! От чего зависит: модули папки. Настройки: channel.enabled, channel.url, channel.http_timeout_ms [строитель];
//! send.bundle_max_blocks, send.private_miss_max, send.private_miss_pause_s, send.private_buy_min_usd,
//! send.private_buy_min_pct, send.tip_matrix_enabled, send.tip_matrix, send.buy_tip_share_pct, send.buy_tip_max_usd [eth_dex]; coin.late_buy [монета].

mod after;
pub mod approval;
pub mod builders;
pub mod bundle;
pub mod cycle;
pub mod guard;
pub mod late;
pub mod path;
pub mod price;
pub mod purpose;
pub mod reserve;
pub mod sale;
pub mod send;
pub mod signed;
pub mod slot;
pub mod stop;
pub mod tip_rule;
pub mod track;
pub mod watch;
pub mod watch_wallet;
