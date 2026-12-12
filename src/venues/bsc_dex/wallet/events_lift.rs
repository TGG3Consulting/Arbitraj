//! Файл: venues/bsc_dex/wallet/events_lift.rs
//! Что делает: решение 517 — подъём головы сети до блока N проверенного перевода на кошелёк, если опрос
//! eth_blockNumber (node/heads.rs, раз в bsc.blocks_poll_ms) ещё не дал N. Только при send.deposit_confirmations = 0
//! (решает events_ready::rx_step). Блок N берётся с узла (node/block_at.rs, +1 запрос через очередь темпа); хеш блока
//! обязан совпасть с blockHash лога (квитанция уже проверена по тому же хешу — events_tx.rs). Тогда время блока —
//! в кэш голов, номер — Heads::observe: продажа строит пробу и предел бандла от головы, и монеты на N уже видны.
//! Любой отказ (ошибка узла, блок неизвестен, другой хеш) — голова не трогается, выпуск ждёт опроса, как раньше.
//! Прецедент — exec/approve_seen.rs (решение 303). Работает для любой сети площадки DEX (своё окружение площадки).
//! Кто вызывает: wallet/events.rs (ветка лога).
//! От чего зависит: node/block_at.rs, node/heads.rs, events_log.rs (Move), pools/listen.rs.
//! Настроек нет.

use super::super::pools::listen::Pools;
use super::events_log::Move;

/// Что делает: поднимает голову до блока перевода по сверенному хешу.
/// Принимает: окружение, перевод. Возвращает: Ok — голова ≥ N (уже была или поднята); Err — причина отказа (для
/// замера dex.balance_event_timing), голова не тронута.
pub async fn lift(p: &Pools, mv: &Move) -> Result<(), String> {
    let n = mv.block;
    if p.heads.latest().is_some_and(|h| h.number >= n) {
        return Ok(());
    }
    let Some(want) = mv.block_hash else {
        return Err("у лога нет blockHash".into());
    };
    let (t, hash) = match super::super::node::block_at::fetch(&p.ctx, n).await {
        Ok(Some(b)) => b,
        Ok(None) => return Err(format!("узел не знает блок {n}")),
        Err(e) => return Err(e.message),
    };
    if hash != want {
        return Err(format!("хеш блока {n} {hash} ≠ хешу лога {want}"));
    }
    p.heads.remember_time(n, t);
    p.heads.observe(n);
    Ok(())
}
