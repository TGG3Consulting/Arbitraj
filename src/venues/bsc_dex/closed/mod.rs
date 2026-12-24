//! Файл: venues/bsc_dex/closed/mod.rs
//! Что делает: решение 627 — закрытая отправка покупок Ethereum: обмен уходит строителям блоков бандлом на точный блок
//! (eth_sendBundle, blockNumber). Откат в блок не попадает, до блока обмен чужим не виден; не вошёл — nonce свободен без
//! отмены. Строители — отдельный список (builders.rs), а не каналы send/channels.rs: выбор каналов сделки, отмены, вывода и
//! разрешений их не видит. Ни один строитель не включён — всё как до решения 627.
//! Кто вызывает: exec/trade.rs (выбор пути), exec/{swap_send, executor/trade}.rs (отправка), venue.rs (список и проверка).
//! От чего зависит: модули папки. Настройки: channel.enabled, channel.url, channel.http_timeout_ms [строитель];
//! send.bundle_max_blocks [eth_dex].

pub mod builders;
pub mod bundle;
pub mod guard;
pub mod path;
pub mod send;
pub mod track;
