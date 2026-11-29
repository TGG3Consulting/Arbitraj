//! Файл: venues/bsc_dex/settings_epoch.rs
//! Что делает: сдвиг поколения настроек во время чтения (решение 352: Store::generation — один счётчик на всё
//! хранилище, растёт на любое изменение любой настройки и на отметку ядра) — ВРЕМЕННАЯ ошибка, а не отказ.
//! Код, который читает настройки и узел, а потом сверяет поколение «до» и «после», раньше отвечал на сдвиг своим
//! отказом (NotApplicable → проверка пула Verdict::Rejected): пул отклонялся с ложной причиной и в повтор
//! dex.verify_retry_s не попадал; при нескольких сетях (bsc_dex, base_dex, eth_dex) так било и правкой чужой сети.
//! Теперь сдвиг — StaleData «настройки сменились во время чтения — повтор» (moved/check): проверка пула — Failed и
//! повтор, сборка плана — отказ сделки без пропуска проверок (не торгуем вслепую), следующая попытка читает заново.
//! Страховка для путей, где отказ — строка, а не код (settle): если поколение сдвинулось за время всей проверки
//! пачки (pools/verify.rs verify), каждый Rejected этой пачки становится Failed с той же причиной и уходит в повтор —
//! настоящий отказ подтвердится следующей проверкой на неизменных настройках.
//! Кто вызывает: pools/verify.rs (settle), места сверки поколения в pools/, exec/, RFQ-модулях (moved, check).
//! От чего зависит: ctx.rs (err, settings), pools/verify.rs (Verdict), gateway/errors.rs.
//! Настройки: нет (сравнивает поколение хранилища настроек).

use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::pools::verify::Verdict;

/// Текст временной ошибки «поколение настроек сдвинулось во время чтения».
pub const MOVED: &str = "настройки сменились во время чтения — повтор";

/// Что делает: временная ошибка сдвига поколения настроек (StaleData — повтор, не отказ).
/// Принимает: окружение адаптера. Возвращает: ошибку с площадкой окружения. Ошибок нет.
pub fn moved(ctx: &Ctx) -> GatewayError {
    ctx.err(ErrorCode::StaleData, MOVED)
}

/// Что делает: сверка поколения настроек с прочитанным до начала чтения.
/// Принимает: окружение, поколение до чтения (ctx.settings.generation()). Возвращает: Ok — не сдвинулось.
/// Ошибки: StaleData (moved) — сдвинулось, чтение повторить.
pub fn check(ctx: &Ctx, before: u64) -> GatewayResult<()> {
    if ctx.settings.generation() == before {
        Ok(())
    } else {
        Err(moved(ctx))
    }
}

/// Что делает: страховка проверки пачки пулов — при сдвиге поколения за время проверки отказ становится повтором.
/// Принимает: итоги проверки, сдвинулось ли поколение за время проверки пачки.
/// Возвращает: те же итоги; при сдвиге каждый Rejected(причина) — Failed(«MOVED: причина»). Ошибок нет.
pub fn settle(verdicts: Vec<Verdict>, moved: bool) -> Vec<Verdict> {
    if !moved {
        return verdicts;
    }
    verdicts
        .into_iter()
        .map(|v| match v {
            Verdict::Rejected(why) => Verdict::Failed(format!("{MOVED}: {why}")),
            other => other,
        })
        .collect()
}

#[cfg(test)]
#[path = "settings_epoch_tests.rs"]
pub(crate) mod tests;
