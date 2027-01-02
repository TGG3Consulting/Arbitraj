//! Файл: core/manual_own/partial_cmd.rs
//! Что делает: решение 588 — команды кнопок ждущей частичной сделки. Порядок: ответ в реестр (partial_wait.rs press) →
//! исполнитель останавливает сделку (Halted) и освобождает монету → дальше существующий ручной путь: «Продать на бирже
//! сейчас» — manual_halted.rs sell_halted (коридор 521, реальный баланс, без порогов убытка), «Беру на себя» — hold.rs.
//! «Продать…» сначала берёт котировку: цены нет — отказ, сделка ждёт дальше. «Беру на себя» работает и без цены: бот ничего
//! не продаёт (taken_value.rs). Вопрос о газе выше потолка — раньше, в commands.rs (manual_gas.rs precheck).
//! Монету успела занять новая сделка — ожидание 405: повтор команды продолжает с остановленной сделки.
//! Кто вызывает: core/commands.rs (PartialSell, PartialTake).
//! От чего зависит: partial_wait.rs, trade_ops.rs (deal_value), manual_halted.rs, hold.rs, coin_ride.rs, manual_wait.rs.
//! Настройки: нет.

use crate::core::coin_key::CoinKey;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};

use super::partial_wait::{self as wait, Kind};

/// Сделка учёта. Ошибки: её нет.
fn deal(core: &Core, id: &str) -> Result<Deal, String> {
    let d = lk(&core.inner.deals).get(id).cloned();
    d.ok_or_else(|| format!("сделки {id} нет"))
}

/// Продолжает ли эта команда ожидание монеты (405): сделка уже остановлена прошлым её проходом. Ошибок нет.
fn resumed(core: &Core, id: &str) -> bool {
    crate::core::manual_wait::current_retry().is_some()
        && wait::waits(id).is_none()
        && deal(core, id).is_ok_and(|d| d.step == Step::Halted)
}

/// Передать решение исполнителю и дождаться остановленной сделки со свободной монетой. Возвращает: чьего разбора ждали.
/// Ошибки: ожидания нет или решение уже принято; исполнитель кончился, а сделка не остановлена.
async fn stop(core: &Core, id: &str, kind: Kind, who: &str) -> Result<String, String> {
    let (seat, z) = wait::press(core, id, kind, who).map_err(|e| format!("сделка {id}: {e}"))?;
    seat.freed().await;
    let step = deal(core, id)?.step;
    if step != Step::Halted {
        return Err(format!("сделка {id} не остановилась (шаг {step:?}) — обновите экран"));
    }
    Ok(z)
}

/// «Продать на бирже сейчас». Принимает: ядро, id сделки, кто. Возвращает: текст. Ошибки: нет котировки (ожидание живёт);
/// ожидание кончилось; как у «Продать сейчас» остановленной сделки.
pub async fn sell(core: &Core, id: &str, who: &str) -> Result<String, String> {
    if !resumed(core, id) {
        let d = deal(core, id)?;
        if wait::waits(id).is_some()
            && let Err(e) = Box::pin(crate::core::trade_ops::deal_value(core, &d)).await
        {
            let at = crate::notify::human::venue(&d.at.0);
            return Err(format!("нет котировки на {at}: {e}; сделка {id} ждёт дальше"));
        }
        stop(core, id, Kind::Sell, who).await?;
    }
    Box::pin(crate::core::manual_halted::sell_halted(core, id, false, None)).await
}

/// «Беру на себя». Принимает: как sell. Возвращает: текст. Ошибки: ожидание кончилось; шаг сделки сменился.
pub async fn take(core: &Core, id: &str, who: &str) -> Result<String, String> {
    if !resumed(core, id) {
        stop(core, id, Kind::Take, who).await?;
    }
    let d = deal(core, id)?;
    let (key, ticker) = (CoinKey::of(d.held_asset()), d.direction.asset.ticker.clone());
    if !crate::core::coin_ride::take(core, &key) {
        let old = format!("по монете {ticker} идёт другая сделка — «Беру на себя» после её окончания");
        return crate::core::manual_wait::defer(core, &key, &ticker, old);
    }
    let got = claim(core, id);
    let r = match got {
        Ok(d) => {
            let why = format!("частичная покупка на {} — забрал человек", crate::notify::human::venue(&d.at.0));
            Ok(Box::pin(super::hold::take(core, d, why, who)).await)
        }
        Err(e) => Err(e),
    };
    crate::core::coin_ride::free_active(core, &key);
    r
}

/// Остановленная сделка → «идёт разбор» под замком учёта: вторая кнопка получит отказ. Ошибки: шаг другой.
fn claim(core: &Core, id: &str) -> Result<Deal, String> {
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(id).ok_or_else(|| format!("сделки {id} нет"))?;
    if d.step != Step::Halted {
        return Err(format!("сделку {id} уже ведёт другая кнопка (шаг {:?})", d.step));
    }
    d.step = Step::Selling;
    Ok(d.clone())
}
