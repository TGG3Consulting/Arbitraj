//! Передаёт в симуляцию проверенное на её блоке количество токенов.
//! При отсутствии достоверного поля сохраняет причину и реальный баланс кошелька.
use super::super::super::check::simulate::Override;
use super::super::{presell_slot, presell_warm};
use super::{Address, GatewayResult, IERC20, Io, Quoting, Ready, call, find};
use crate::core::types::NoCredit;
use alloy_primitives::U256;

/// Подготовка симуляции: подмена (слот найден), пометка (почему подмены нет), прочитанный баланс входа.
pub(super) struct Prep {
    pub(super) credit: Option<Override>,
    pub(super) note: Option<String>,
    pub(super) have: Option<U256>,
    pub(super) n: u64,
    pub(super) warm: bool,
    pub(super) stamp: Option<presell_warm::Stamp>,
    /// Почему подмены нет (вид и текст) — для PresellShort (core/presell_seen.rs); None — подмена есть или не нужна.
    pub(super) miss: Option<(NoCredit, String)>,
}

/// Подмена баланса входа (см. шапку). Принимает: котировку, сделку (блок r.at), кошелёк, вход. Возвращает: Prep;
/// настройка не задана — всё пусто (dry_sim как до решения). Ошибки: узел (баланс входа); сбой настройки, поиска или
/// чтения слова слота — пометка, не ошибка.
pub(super) async fn prepare(
    q: &Quoting,
    r: &Ready,
    wallet: Address,
    io: &Io<'_>,
) -> GatewayResult<Prep> {
    let mut p = Prep {
        credit: None,
        note: None,
        have: None,
        n: 0,
        warm: false,
        stamp: None,
        miss: None,
    };
    let Some(token) = io.token_in else {
        return Ok(p);
    };
    p.n = match presell_slot::scan(&q.ctx) {
        Ok(Some(n)) => n,
        Ok(None) => {
            let why = format!(
                "{} не задана — подмена баланса выключена",
                presell_slot::SETTING
            );
            p.miss = Some((NoCredit::Off, why));
            return Ok(p);
        }
        Err(e) => {
            let why = format!("{}: {} (решение 407)", presell_slot::SETTING, e.message);
            p.note = Some(why.clone());
            p.miss = Some((NoCredit::Node, why));
            return Ok(p);
        }
    };
    let tag = call::block_tag(r.at.number);
    let owner = IERC20::balanceOfCall { owner: wallet };
    let block = r.at.number;
    // Ревью М-a: слот уже в кэше — баланс и слово слота читаются параллельно (круга до узла не добавляется).
    if presell_warm::applies(&q.ctx) {
        let cache = q.ctx.evm_chain.presell();
        let generation = q.ctx.settings.generation();
        let record = match cache.read(wallet, token, block, generation) {
            // Живой CREO 29.11: фон не успел дать запись блока котировки — урезание 380 по источникам вместо полного
            // объёма решения 407. Записи этого блока нет — та же проверка на этом блоке сейчас (presell_warm/inline.rs);
            // отказ проверки этого блока (запись есть) окончателен — не повторяется.
            Err(reason) if !cache.settled(wallet, token, block, generation) => {
                presell_warm::prove(&q.ctx, wallet, token, block)
                    .await
                    .map_err(|(k, why)| (k, format!("{reason}; проверка на блоке сделки: {why}")))
            }
            other => other.map_err(|why| (NoCredit::Unproven, why)),
        };
        p.warm = true;
        match record {
            Ok((stamp, field, have)) => {
                p.stamp = Some(stamp);
                p.have = Some(have);
                if have < io.need {
                    p.credit = field.credit(io.need);
                    p.note = Some(if p.credit.is_some() {
                        q.ctx.evm_chain.presell().totals()
                    } else {
                        let why = format!(
                            "объём превышает uint{} баланса — штатное пополнение",
                            field.max.bit_len()
                        );
                        p.miss = Some((NoCredit::TooWide, why.clone()));
                        why
                    });
                }
            }
            Err((kind, reason)) => {
                p.miss = Some((kind, reason.clone()));
                p.have = Some(call::view(&q.ctx, token, &owner, &tag).await?);
                p.note = Some(format!(
                    "{reason} — штатное пополнение (решение 407), {}",
                    q.ctx.evm_chain.presell().totals()
                ));
            }
        }
        return Ok(p);
    }
    let known = find::cached(q.ctx.place.id, token);
    let (have, raw) = match known {
        Some(s) => {
            let (h, w) = tokio::join!(
                call::view(&q.ctx, token, &owner, &tag),
                find::word(&q.ctx, (token, wallet, s), block)
            );
            (h?, Some(w))
        }
        None => (call::view(&q.ctx, token, &owner, &tag).await?, None),
    };
    p.have = Some(have);
    if have >= io.need {
        return Ok(p);
    }
    let checked = match known {
        Some(s) => Ok(s),
        None => find::find(&q.ctx, token, wallet, io.need, r.at, p.n).await,
    };
    let checked = match (checked, raw) {
        (Ok(s), Some(w)) => w.and_then(|w| find::unpacked(w, have)).map(|()| s),
        (Ok(s), None) => find::word(&q.ctx, (token, wallet, s), block)
            .await
            .and_then(|w| find::unpacked(w, have))
            .map(|()| s),
        (Err(why), _) => Err(why),
    };
    match checked {
        Ok(s) => p.credit = Some(presell_slot::credit(token, wallet, s, io.need)),
        Err(why) => {
            p.miss = Some((NoCredit::Unproven, why.clone()));
            p.note = Some(format!("{why} — источники, как раньше"));
        }
    }
    Ok(p)
}
