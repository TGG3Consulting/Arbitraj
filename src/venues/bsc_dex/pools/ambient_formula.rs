//! Файл: venues/bsc_dex/pools/ambient_formula.rs
//! Что делает: решение 581 (этап 2, Ambient) — к лесенке пула на блоке `at` (pools/ambient_levels.rs load) читает слова
//! CrocSwapDex.readSlot (DECISIONS 581 п. 8) тремя пачками multicall того же блока:
//! 1) спецификация пула (65545) и два слова кривой (65551) → текущий тик;
//! 2) окно карты: слова terminus mezzKey ± dex.tick_words (то же «слов битмапа вокруг текущего тика», что у V3/CL) и
//!    слова mezzanine их lobby;
//! 3) уровни (65538) всех тиков, отмеченных в прочитанных словах terminus.
//!
//! Сторона exact ⇔ calcImpact формулой (math/croc_impact.rs) совпал до wei со всеми точками этого чтения, годных точек
//! ≥ 2 (math/ladder_proof.rs; порог — quote/side_fit.rs min_units). Обмен за окном (слова нет) — формулы нет на этой
//! точке, сторона на лесенке. Отказ чтения или dex.tick_words не задана — лесенка, не ошибка пула и не пауза.
//! Нагрузка: +3 eth_call (multicall) на чтение лесенки пула.
//! Кто вызывает: pools/ambient_levels.rs (load).
//! От чего зависит: pools/balancer_v1.rs (data, views), node/call.rs, math/croc_impact.rs, math/croc_census.rs,
//! math/croc_roll.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/ambient.rs.
//! Настройки: dex.tick_words (окно слов), dex.quoter_max_diff_pct (порог годной точки), dex.multicall3.

use std::collections::{BTreeSet, HashMap};

use alloy_primitives::{B256, U256};
use serde_json::Value;

use crate::core::types::ambient::{Formula, State};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::croc_census::{lobby_key, mezz_key};
use super::super::math::croc_impact::{self as ci, Reads, mezz_slot, term_slot};
use super::super::math::croc_roll::tick_at;
use super::super::math::ladder_proof;
use super::super::node::call;
use super::balancer_v1::{data, views};

alloy::sol! {
    interface ICrocRead {
        function readSlot(uint256 slot) external view returns (uint256);
    }
}

/// Читает слоты в words одной пачкой. Ошибки: узел, ABI.
async fn read(c: &Ctx, s: &State, slots: &[B256], at: &Value, words: &mut HashMap<B256, U256>) -> GatewayResult<()> {
    let calls: Vec<_> =
        slots.iter().map(|k| data(s.dex, ICrocRead::readSlotCall { slot: U256::from_be_bytes(k.0) })).collect();
    let r = views(c, &calls, at).await?;
    for (k, raw) in slots.iter().zip(&r) {
        words.insert(*k, call::decode::<ICrocRead::readSlotCall>(raw)?);
    }
    Ok(())
}

/// Слова формулы на `at`. Ошибки: настройка, узел, ABI, цена вне пределов.
async fn words(c: &Ctx, s: &State, at: &Value) -> GatewayResult<Formula> {
    let bad = || c.err(ErrorCode::NotApplicable, "Ambient 581: кривая пула без формулы");
    let n = i32::try_from(c.int("dex.tick_words")?).map_err(|_| bad())?;
    let h = s.market.id();
    let curve = ci::slot(h, ci::CURVE);
    let next = B256::from(U256::from_be_bytes(curve.0).wrapping_add(U256::ONE));
    let mut w = HashMap::new();
    read(c, s, &[ci::spec_slot(h), curve, next], at, &mut w).await?;
    let (cv, _, _) = ci::curve(&Reads { hash: h, words: &w }).map_err(|_| bad())?;
    let mid = mezz_key(tick_at(cv.price).map_err(|_| bad())?);
    let mezz: Vec<i32> =
        (mid.saturating_sub(n)..=mid.saturating_add(n)).filter(|m| i16::try_from(*m).is_ok()).collect();
    let lobbies: BTreeSet<i32> = mezz.iter().map(|m| lobby_key(m << 8)).collect();
    let mut want: Vec<B256> = mezz.iter().map(|m| term_slot(h, *m)).collect();
    want.extend(lobbies.iter().map(|l| mezz_slot(h, *l)));
    read(c, s, &want, at, &mut w).await?;
    let mut levels = Vec::new();
    for m in &mezz {
        let bm = w.get(&term_slot(h, *m)).copied().unwrap_or_default();
        levels.extend((0..256usize).filter(|b| bm.bit(*b)).map(|b| ci::level_slot(h, (m << 8) + b as i32)));
    }
    if !levels.is_empty() {
        read(c, s, &levels, at, &mut w).await?;
    }
    Ok(Formula { pool_hash: h, words: w })
}

/// Доказанность сторон (чистая): сторона 0 — вход base. Ошибок нет.
pub fn exact(s: &State, f: &Formula, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&s.levels[side], min_out, |x| ci::swap_out(f, side, x).ok()))
}

/// Состояние со словами и доказательством; отказ чтения — как есть. Ошибок нет.
pub(super) async fn proved(c: &Ctx, at: &Value, mut s: State) -> State {
    let Ok(f) = words(c, &s, at).await else {
        return s;
    };
    if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
        s.exact = exact(&s, &f, min_out);
    }
    s.formula = Some(std::sync::Arc::new(f));
    s
}
