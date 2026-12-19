//! Файл: venues/bsc_dex/send/l1_unused.rs
//! Что делает: решение 585 (вопрос 1 решения 437) — настройки settings::catalog::send::L1_UNUSED (send.max_wait_blocks,
//! send.bundle_max_blocks, send.cancel_*) у площадки с dex.gas_mode = eip1559_l1 не обязательны: её трекер без отмен и
//! бандлов (send/track.rs → send/track_l1.rs при SendCfg.drop_wait) их не читает. У legacy / Base / Ethereum — как
//! раньше: не задана — отправки нет.
//! Кто вызывает: send/tx.rs (SendCfg::read).
//! От чего зависит: gateway/errors.rs.
//! Настройки: нет своих.

use crate::gateway::errors::{ErrorCode, GatewayResult};

/// Что делает: не заданная настройка у eip1559_l1 — значение `unused` (трекер его не читает). Принимает: eip1559_l1 ли
/// площадка, результат чтения, значение «не используется». Возвращает: прочитанное или `unused`. Ошибки: прежние — у
/// других сетей и любая ошибка, кроме «не задана» (неверное значение — по-прежнему отказ).
pub fn optional<T>(l1: bool, read: GatewayResult<T>, unused: T) -> GatewayResult<T> {
    match read {
        Err(e) if l1 && e.code == ErrorCode::NotConfigured => Ok(unused),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::errors::GatewayError;
    use crate::settings::catalog::send::L1_UNUSED;

    fn err(code: ErrorCode) -> GatewayResult<u64> {
        Err(GatewayError::new(code, None, "x"))
    }

    /// У eip1559_l1 «не задана» — значение «не используется»; у других сетей и при неверном значении — отказ, как раньше.
    #[test]
    fn only_missing_and_only_l1() {
        assert_eq!(optional(true, err(ErrorCode::NotConfigured), 0).unwrap(), 0);
        assert!(optional(false, err(ErrorCode::NotConfigured), 0).is_err());
        assert!(optional(true, err(ErrorCode::BadResponse), 0).is_err());
        assert_eq!(optional(true, Ok(7u64), 0).unwrap(), 7);
        assert_eq!(optional(false, Ok(7u64), 0).unwrap(), 7);
    }

    /// Необязательны ровно настройки списка L1_UNUSED: SendCfg::read читает их только через optional.
    #[test]
    fn send_cfg_reads_exactly_the_list() {
        // Только тело SendCfg::read: ladder_cfg (лестница отмен legacy, решение 496) читает надбавку и число отмен
        // напрямую законно — у eip1559_l1 лестницы нет (ladder_of → None).
        let all = include_str!("tx.rs");
        let start = all
            .find("pub fn read(ctx: &Ctx) -> GatewayResult<Self>")
            .unwrap();
        let end = start + all[start..].find("fn ladder_of(").unwrap();
        let src = &all[start..end];
        for name in L1_UNUSED {
            let lazy = format!("int(\"{name}\")");
            let lazy_dec = format!("dec(\"{name}\")");
            assert!(
                src.contains(&lazy) || src.contains(&lazy_dec),
                "{name}: не через optional"
            );
            assert!(!src.contains(&format!("ctx.int(\"{name}\")")), "{name}");
            assert!(!src.contains(&format!("ctx.dec(\"{name}\")")), "{name}");
        }
    }
}
