//! Файл: venues/bsc_dex/pools/depth.rs
//! Что делает: делит пулы пачки на «глубокие» (все события в подписке) и «мелкие» — мельче
//! dex.min_pool_liquidity_usd в ОБА направления в полосе цены (решение 73, pools/depth_book.rs) и ни одну сторону не
//! пропускает сумма пробы (решение 393, quote/side_fit.rs), или пустые: у них в подписке только добавление
//! ликвидности (pools/group.rs). Каждое уведомление узла по WebSocket платное, а мелкий пул
//! не котируется, не сверяется и не участвует в пробе (quote/select.rs, deep_side) — его обмены слушать незачем.
//! Ликвидность растёт только событием добавления: оно будит пул — перечитывание, и если пул стал глубоким, он
//! возвращается в полную подписку (pools/admit.rs wake); обратный переход — при следующем переподключении пачки.
//! Решение 694: пул, ставший глубоким без этого события, находят перепроверки спящих — judge (pools/asleep_lap.rs, asleep_judge.rs).
//! Источник событий «квитанции блоков» (bsc.pool_events_source = receipts, решение 68): события приходят все и даром —
//! пулы НЕ спят, глубина пересчитывается на каждой смене состояния (touch). Смена источника на лету переподключает
//! пачки (pools/session.rs): на receipts — спящие пулы перечитываются и слушаются полностью, на ws — засыпают по
//! правилам.
//! Глубину не посчитать (не задана настройка, нет курса промежуточной монеты, пул не прочитан) — пул глубокий:
//! слушаем всё, как раньше, причина — одной записью в журнал.
//! Полоса цены вышла за прочитанные слова битмапа (off_map) — карта перечитывается вокруг нового тика сразу; у Algebra —
//! при dex.algebra_off_map_reread = да (решение 320, pools/off_map_algebra.rs).
//! Кто вызывает: pools/admit.rs (deep, mark), pools/{asleep_lap, asleep_judge}.rs (judge), pools/listen_log.rs (touch — на каждой отправке пула ядру; off_map —
//! после события).
//! От чего зависит: quote/select.rs (deep_side), quote/emptiness.rs, registry.rs, depth_book.rs, progress.rs, tokens.rs,
//! off_map_algebra.rs (решение 320).
//! Настройки: bsc.pool_events_source [вся система]; dex.algebra_off_map_reread [bsc_dex] (через off_map_algebra.rs);
//! через depth_book.rs — dex.min_pool_liquidity_usd,
//! dex.depth_band_pct, dex.depth_hysteresis_pct, dex.depth_log_min_s [bsc_dex].

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::super::quote::{emptiness, select, shallow_pick};
use super::listen::Pools;

/// Глубокий ли пул (см. шапку). Принимает: окружение, ссылку на прочитанный пул. Возвращает: true — слушать всё;
/// false — только добавление ликвидности. Пул без записи в реестре — глубокий. Ошибок нет.
pub async fn deep(p: &Pools, r: &PoolRef) -> bool {
    // Квитанции блоков: события все и даром — пулы не спят (решение 73).
    if p.ctx.text("bsc.pool_events_source").ok().as_deref() == Some("receipts") {
        return true;
    }
    match judge(p, r).await {
        Ok(v) => v,
        Err(why) => {
            // Решение 639: причина одна, а токен в тексте у каждого пула свой — 24.12 на Ethereum 55 544 записи за 20 минут.
            if let Some(n) = p.signals.tenfold(&why) {
                let msg = format!(
                    "Глубина пула не считается ({why}) — такие пулы слушаются полностью (все события); с начала подписки \
                     причина встретилась {n} раз (вопросы о глубине, не разные пулы), следующая запись — на {}-м",
                    n.saturating_mul(10)
                );
                p.ctx.log(Level::Warn, "dex.pool", msg, None).await;
            }
            true
        }
    }
}

/// Вердикт глубины по памяти, без «не считается — значит глубокий» (решение 694): перепроверка спящих (asleep_lap.rs,
/// asleep_judge.rs) по нему будит, и пропавший на миг курс не должен разбудить все пары этого токена. К узлу не ходит.
/// Принимает: окружение, ссылку. Возвращает: слушать ли пул целиком. Ошибки (текст): глубину не посчитать.
pub async fn judge(p: &Pools, r: &PoolRef) -> Result<bool, String> {
    let Some(e) = p.reg.entry(r) else {
        return Ok(true);
    };
    if emptiness::empty(&e) {
        return Ok(false);
    }
    let usdt = p.tokens.usdt(&p.ctx).map_err(|e| e.message)?;
    let dec = p
        .tokens
        .decimals(&p.ctx, usdt)
        .await
        .map_err(|e| e.message)?;
    // Мелкий пул уже спит — его порог проверяется по свежему состоянию, а не по флагу.
    let mut probe = (*e).clone();
    probe.asleep = false;
    Ok(
        select::deep_side(&p.ctx, &p.reg, &p.tokens, &probe, dec, select::Need::Any)?.is_none()
        // Решение 393 (t178): мелкий пул, у которого хоть одну сторону пропускает сумма пробы, — в котировке и сверке
        // (quote/select.rs), его обмены слушаются: иначе состояние старело бы, и пул, ставший глубоким после обмена
        // (кит купил монету — резерв USDT вырос), не был бы замечен до переподключения пачки.
        // Ревью t178 (Б2): только в пределе dex.shallow_pools_per_pair пары (quote/shallow_pick.rs).
        || shallow_pick::admitted(&p.ctx, &p.reg, &p.tokens, dec, &probe),
    )
}

/// Отмечает в реестре, слушается ли пул только по добавлению ликвидности. Ошибок нет.
pub fn mark(p: &Pools, r: &PoolRef, asleep: bool) {
    p.reg.update(r, |e| e.asleep = asleep);
}

/// Глубина пула по направлениям — заново на каждой смене состояния (решение 73, pools/depth_book.rs): журнал о смене
/// «глубокий ↔ мелкий» — сразу, а не при следующей котировке; направление стало глубоким — «пул готов» (налоги и
/// сверка, ждущие глубокого пула, проверяются сразу). Знаки USDT ещё не известны или глубина не считается — без
/// пересчёта (причину покажет отбор пула). Ошибок нет.
pub fn touch(p: &Pools, r: &PoolRef) {
    // Решение 409 (t194, п.4): запись без копирования (Arc) — на каждую смену состояния пула.
    let Some(e) = p.reg.entry(r).filter(|e| e.valid && !e.asleep) else {
        return;
    };
    let Some(dec) = p
        .tokens
        .usdt(&p.ctx)
        .ok()
        .and_then(|u| p.tokens.decimals_known(u))
    else {
        return;
    };
    // Стало глубоким — «пул готов» подаёт сам depth_book.rs (on_rise), кто бы ни посчитал первым.
    let _ = p.reg.depth().depth(&p.ctx, &p.reg, &p.tokens, &e, dec);
}

/// Полоса цены вышла за прочитанные слова битмапа (решение 73): цена ушла от тика, вокруг которого карта читалась, и
/// глубина считалась бы не целиком — карту пора перечитать вокруг нового тика, не дожидаясь переподключения
/// (pools/listen_log.rs). Края полосы — в пределах TickMath. Не V3/CL, нет карты, полоса не задана — false. Решение 296:
/// проверяется только полоса глубины dex.depth_band_pct; полоса чтения dex.tick_read_band_pct сюда не входит (карта
/// перечитывается вокруг нового тика тем же word_range — уже с полосой чтения). Решение 320: Algebra (V1/V1.9 и
/// Integral) — та же проверка при dex.algebra_off_map_reread = да и только если перечитывание даст другое окно
/// (pools/off_map_algebra.rs); не задана — false, как раньше. Ошибок нет.
pub fn off_map(ctx: &super::super::ctx::Ctx, e: &super::registry::Entry) -> bool {
    use super::super::math::tick_math::{MAX_TICK, MIN_TICK};
    use super::super::quote::depth_band::band_ticks;
    use crate::core::types::PoolState;
    use rust_decimal::prelude::ToPrimitive;
    let Some(map) = e.ticks.as_ref() else {
        return false;
    };
    let tick = match e.pool.state {
        PoolState::V3 { tick, .. } | PoolState::Cl { tick, .. } => tick,
        PoolState::Algebra { tick, .. } if super::off_map_algebra::enabled(ctx) => tick,
        _ => return false,
    };
    let Some(b) = ctx
        .dec("dex.depth_band_pct")
        .ok()
        .and_then(|p| (p / rust_decimal::Decimal::ONE_HUNDRED).to_f64())
    else {
        return false;
    };
    let (Some(up), Some(down)) = (band_ticks(b, true), band_ticks(b, false)) else {
        return false;
    };
    let d = up.max(down);
    let lo = tick.saturating_sub(d).clamp(MIN_TICK, MAX_TICK);
    let hi = tick.saturating_add(d).clamp(MIN_TICK, MAX_TICK);
    let out = !(map.covers(lo) && map.covers(hi));
    match e.pool.state {
        PoolState::Algebra { .. } => out && super::off_map_algebra::helps(ctx, e, map, tick),
        _ => out,
    }
}
