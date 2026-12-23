//! Файл: venues/bsc_dex/send/cancel_cfg.rs
//! Что делает: настройки отмен площадки DEX (решение 585):
//! - optional — настройки settings::catalog::send::L1_UNUSED (send.max_wait_blocks, send.bundle_max_blocks,
//!   send.cancel_*) у dex.gas_mode = eip1559_l1 не обязательны: трекер без отмен и бандлов (send/track.rs →
//!   send/track_l1.rs при SendCfg.drop_wait) их не читает; у legacy / Base / Ethereum — как раньше;
//! - ladder_of / ladder_cfg — лестница цены отмены (решение 496, send/ladder.rs) из потолка send.exit_gas_cap_gwei,
//!   надбавки и числа отмен; перенесено из send/tx.rs без изменения поведения (предел размера); у eip1559_l1 — None.
//!
//! Кто вызывает: send/tx.rs (SendCfg::read; реэкспорт ladder_cfg), quote/gas.rs, connection_gas.rs.
//! От чего зависит: gateway/errors.rs, send/{gas_mode, ladder}.rs, num.rs, ctx.rs.
//! Настройки: send.exit_gas_cap_gwei, send.cancel_gas_bump_pct, send.cancel_max_attempts, dex.gas_mode [площадка DEX].

use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::gas_mode::{self, GasMode};
use super::ladder::Ladder;

/// Что делает: не заданная настройка у eip1559_l1 — значение `unused` (трекер его не читает). Принимает: eip1559_l1 ли
/// площадка, результат чтения, значение «не используется». Возвращает: прочитанное или `unused`. Ошибки: прежние — у
/// других сетей и любая ошибка, кроме «не задана» (неверное значение — по-прежнему отказ).
pub fn optional<T>(l1: bool, read: GatewayResult<T>, unused: T) -> GatewayResult<T> {
    match read {
        Err(e) if l1 && e.code == ErrorCode::NotConfigured => Ok(unused),
        r => r,
    }
}

/// Что делает: лестница из потолка send.exit_gas_cap_gwei и уже прочитанных шага и числа ступеней. Принимает: окружение,
/// send.cancel_gas_bump_pct, send.cancel_max_attempts. Возвращает: None — потолок не задан или модель газа не legacy.
/// Ошибки: NotConfigured — dex.gas_mode не задана, потолок не переводится в wei; Internal хранилища.
pub(super) fn ladder_of(ctx: &Ctx, bump_pct: Decimal, steps: u64) -> GatewayResult<Option<Ladder>> {
    let cap = match ctx.dec("send.exit_gas_cap_gwei") {
        Ok(c) => c,
        Err(e) if e.code == ErrorCode::NotConfigured => return Ok(None),
        Err(e) => return Err(e),
    };
    if gas_mode::read(ctx)? != GasMode::Legacy {
        return Ok(None);
    }
    let cap_wei = num::to_units(cap * Decimal::from(1_000_000_000u64), 0).ok_or_else(|| {
        ctx.not_set(
            "send.exit_gas_cap_gwei",
            "send.exit_gas_cap_gwei не переводится в wei",
        )
    })?;
    Ok(Some(Ladder {
        cap_wei,
        bump_pct,
        steps,
    }))
}

/// Что делает: лестница для пути без SendCfg (котировка продажи выхода, «Газ сети») — те же настройки, прочитанные
/// сейчас. Принимает: окружение. Возвращает: None — потолок не задан или модель газа не legacy.
/// Ошибки: NotConfigured — потолок задан, а send.cancel_gas_bump_pct или send.cancel_max_attempts нет.
pub fn ladder_cfg(ctx: &Ctx) -> GatewayResult<Option<Ladder>> {
    // Решение 585: у eip1559_l1 отмен и лестницы нет — надбавка и число отмен (L1_UNUSED) не читаются.
    if matches!(ctx.dec("send.exit_gas_cap_gwei"), Err(e) if e.code == ErrorCode::NotConfigured)
        || matches!(gas_mode::read(ctx), Ok(GasMode::Eip1559L1))
    {
        return Ok(None);
    }
    ladder_of(
        ctx,
        ctx.dec("send.cancel_gas_bump_pct")?,
        ctx.int("send.cancel_max_attempts")?,
    )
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
        // Только тело SendCfg::read: ladder_cfg этого файла читает надбавку и число отмен только у legacy.
        let all = include_str!("tx.rs");
        let start = all
            .find("pub fn read(ctx: &Ctx) -> GatewayResult<Self>")
            .unwrap();
        let end = start + all[start..].find("\n}\n").unwrap();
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

    /// Решение 585 (суд по критике Б1): все читатели настроек L1_UNUSED во всём src известны и у eip1559_l1 их не
    /// требуют: send/tx.rs (SendCfg::read — optional), send/cancel_cfg.rs (ladder_cfg: у eip1559_l1 сразу None,
    /// лестница только legacy), core/day_reserve_math.rs (у сети без отмен потолок не читается — cancels),
    /// resubscribe_wallets.rs (повтор только legacy-отмены, первый байт RLP ≥ 0xc0; тип 2 Arbitrum — None), каталог.
    /// Новый читатель — падение: проверить его у eip1559_l1 и добавить сюда.
    #[test]
    fn every_reader_is_known() {
        const KNOWN: [&str; 5] = [
            "venues/bsc_dex/send/tx.rs",
            "venues/bsc_dex/send/cancel_cfg.rs",
            "core/day_reserve_math.rs",
            "venues/bsc_dex/resubscribe_wallets.rs",
            "settings/catalog/send.rs",
        ];
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        let mut found = Vec::new();
        for f in files {
            let rel = f
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel.contains("test") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            if L1_UNUSED.iter().any(|n| text.contains(&format!("\"{n}\""))) {
                found.push(rel);
            }
        }
        found.sort();
        let mut want: Vec<String> = KNOWN.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(found, want, "читатели настроек L1_UNUSED");
    }
}
