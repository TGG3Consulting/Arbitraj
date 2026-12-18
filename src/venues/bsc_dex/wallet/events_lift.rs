//! Файл: venues/bsc_dex/wallet/events_lift.rs
//! Что делает: решение 576 (бывш. 517 release-1216) — подъём головы сети до блока N проверенного перевода на кошелёк, если опрос
//! eth_blockNumber (node/heads.rs, раз в bsc.blocks_poll_ms) ещё не дал N. Только при send.deposit_confirmations = 0
//! (решает events_ready::rx_step). Блок N берётся с узла (node/block_at.rs, +1 запрос через очередь темпа); хеш блока
//! обязан совпасть с blockHash лога (квитанция уже проверена по тому же хешу — events_tx.rs). Тогда время блока —
//! в кэш голов, номер — Heads::observe: продажа строит пробу и предел бандла от головы, и монеты на N уже видны.
//! Любой отказ (ошибка узла, блок неизвестен, другой хеш) — голова не трогается, выпуск ждёт опроса, как раньше.
//! Прецедент — exec/approve_seen.rs (решение 303). Работает для любой сети площадки DEX (своё окружение площадки).
//! Перенос 576 (Т1, решение владельца 18.12.2026): подъём включаемый — send.deposit_head_lift площадки DEX своей сети
//! (enabled). Условие подъёма доказано записью только своего узла BSC; у других сетей свои узлы — проверка в бою.
//! Не задана или не читается — включено (решение владельца); «нет» — подъёма нет, выпуск ждёт опроса головы.
//! Кто вызывает: wallet/events.rs (ветка лога: enabled, lift).
//! От чего зависит: node/block_at.rs, node/heads.rs, events_log.rs (Move), pools/listen.rs.
//! Настройки: send.deposit_head_lift [площадка DEX] — только чтение.

use super::super::pools::listen::Pools;
use super::events_log::Move;

/// Что делает: перенос 576 — подъём головы включён у площадки (send.deposit_head_lift). Читается на каждом логе:
/// смена значения действует со следующего лога. Принимает: окружение. Возвращает: «нет» — false; «да», не задана или
/// не читается — true (решение владельца: по умолчанию включено, настройка только для выключения). Ошибок нет.
pub fn enabled(p: &Pools) -> bool {
    p.ctx.flag("send.deposit_head_lift").unwrap_or(true)
}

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
