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
//! Нагрузка: +3 eth_call (multicall) на фоновое чтение лесенки пула; перед сделкой — 0 (pools/ambient_order.rs).
//! Кто вызывает: pools/ambient_levels.rs (load), pools/ambient_order.rs (plan, width, slot_call, word).
//! От чего зависит: pools/balancer_v1.rs (data, views), node/call.rs, math/croc_impact.rs, math/croc_census.rs,
//! math/croc_roll.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/ambient.rs.
//! Настройки: dex.tick_words (окно слов), dex.quoter_max_diff_pct (порог годной точки), dex.multicall3.

use std::collections::{BTreeSet, HashMap};

use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::Value;

use crate::core::types::ambient::{Formula, State};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::croc_census::{lobby_key, mezz_key};
use super::super::math::croc_impact::{self as ci, Reads, level_slot, mezz_slot, term_slot};
use super::super::math::croc_roll::tick_at;
use super::super::math::ladder_proof;
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::order_read::Ask;

alloy::sol! {
    interface ICrocRead {
        function readSlot(uint256 slot) external view returns (uint256);
    }
}

/// Чтение слова `k`.
pub(super) fn slot_call(dex: Address, k: B256) -> Ask {
    data(dex, ICrocRead::readSlotCall { slot: U256::from_be_bytes(k.0) })
}

/// Слово из ответа slot_call. Ошибки: ABI.
pub(super) fn word(raw: &Bytes) -> GatewayResult<U256> {
    call::decode::<ICrocRead::readSlotCall>(raw)
}

/// Читает слоты в words одной пачкой. Ошибки: узел, ABI.
async fn read(c: &Ctx, s: &State, slots: &[B256], at: &Value, words: &mut HashMap<B256, U256>) -> GatewayResult<()> {
    let calls: Vec<_> = slots.iter().map(|k| slot_call(s.dex, *k)).collect();
    let r = views(c, &calls, at).await?;
    for (k, raw) in slots.iter().zip(&r) {
        words.insert(*k, word(raw)?);
    }
    Ok(())
}

/// Слоты, нужные формуле, по уже известным словам `w`, ближние к цене — первыми: спецификация и кривая; по ним — слова
/// terminus mezzKey ± n и mezzanine их lobby; по известным словам terminus — уровни отмеченных тиков. Ошибок нет.
pub fn plan(h: B256, w: &HashMap<B256, U256>, n: i32) -> Vec<B256> {
    let curve = ci::slot(h, ci::CURVE);
    let mut out = vec![ci::spec_slot(h), curve, B256::from(U256::from_be_bytes(curve.0).wrapping_add(U256::ONE))];
    let Some(tick) = ci::curve(&Reads { hash: h, words: w }).ok().and_then(|(c, _, _)| tick_at(c.price).ok()) else {
        return out;
    };
    let mid = mezz_key(tick);
    // (расстояние до цены в тиках, слот): при нехватке места в пачке обрезаются дальние.
    let mut far: Vec<(i32, B256)> = Vec::new();
    let mezz = (mid.saturating_sub(n)..=mid.saturating_add(n)).filter(|m| i16::try_from(*m).is_ok());
    let mut lobbies = BTreeSet::new();
    for m in mezz {
        let (first, term) = (m << 8, term_slot(h, m));
        lobbies.insert(lobby_key(first));
        far.push(((first - tick).max(tick - first - 255).max(0), term));
        let bm = w.get(&term).copied().unwrap_or_default();
        let ticks = (0..256usize).filter(|b| bm.bit(*b)).map(|b| first + b as i32);
        far.extend(ticks.map(|t| ((t - tick).abs(), level_slot(h, t))));
    }
    far.sort_by_key(|(d, _)| *d);
    out.extend(lobbies.iter().map(|l| mezz_slot(h, *l)));
    out.extend(far.into_iter().map(|(_, k)| k));
    out
}

/// dex.tick_words числом тиковых слов. Ошибки: настройка.
pub(super) fn width(c: &Ctx) -> GatewayResult<i32> {
    let n = c.int("dex.tick_words")?;
    i32::try_from(n).map_err(|_| c.err(ErrorCode::NotApplicable, "Ambient 581: dex.tick_words вне int32"))
}

/// Слова формулы на `at` (три пачки, см. шапку). Ошибки: настройка, узел, ABI, цена вне пределов.
async fn words(c: &Ctx, s: &State, at: &Value) -> GatewayResult<Formula> {
    let (n, h) = (width(c)?, s.market.id());
    let mut w = HashMap::new();
    for _ in 0..3 {
        let want: Vec<B256> = plan(h, &w, n).into_iter().filter(|k| !w.contains_key(k)).collect();
        if !want.is_empty() {
            read(c, s, &want, at, &mut w).await?;
        }
    }
    let known = ci::curve(&Reads { hash: h, words: &w }).is_ok_and(|(v, _, _)| tick_at(v.price).is_ok());
    if !known {
        return Err(c.err(ErrorCode::NotApplicable, "Ambient 581: кривая пула без формулы"));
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
        s.proven = [0, 1].map(|i| if s.exact[i] { s.levels[i].len() } else { 0 });
    }
    s.formula = Some(std::sync::Arc::new(f));
    s
}
