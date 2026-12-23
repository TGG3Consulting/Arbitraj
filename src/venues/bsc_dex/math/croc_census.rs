//! Файл: venues/bsc_dex/math/croc_census.rs
//! Что делает: решение 581 (этап 2, Ambient) — поиск следующего тика с ликвидностью по битовым картам CrocSwap
//! (CrocSwap-Protocol@d65b20f): lens/CrocImpact.sol pinBitmap, pinTermMezz, spillOverPin, doesSpillBit, seekMezzSpill,
//! seekAtTerm, seekAtMezz, seekLobbyUp/Down, rootsForBorder (:189-327) и libraries/Bitmaps.sol (truncateBitmap,
//! bitAfterTrunc, isBitSet, lobby/mezz/term ключи и биты, weld*). Слова карт и уровни тиков — через Reads
//! (math/croc_impact.rs): нет слова — Stop::Missing (формулы нет), не выдумываем.
//! Кто вызывает: math/croc_impact.rs.
//! От чего зависит: math/croc_impact.rs (Reads, R).
//! Настройки: нет.

use alloy_primitives::U256;

use super::croc_impact::{R, Reads};

/// Bitmaps.zeroTick: int24 max / min.
pub const TICK_UP: i32 = (1 << 23) - 1;
pub const TICK_DOWN: i32 = -(1 << 23);

/// truncateBitmap (сдвиг ≥ 256 — ноль, как EVM).
fn truncate(bm: U256, shift: u16, right: bool) -> U256 {
    if shift >= 256 {
        return U256::ZERO;
    }
    let s = usize::from(shift);
    if right { (bm >> s) << s } else { (bm << s) >> s }
}

/// bitAfterTrunc: (бит, пусто ли).
fn bit_after(bm: U256, shift: u16, right: bool) -> (u8, bool) {
    let b = truncate(bm, shift, right);
    if b.is_zero() {
        return (0, true);
    }
    let i = if right { b.trailing_zeros() } else { 255 - b.leading_zeros() };
    (i as u8, false)
}

/// isBitSet.
fn is_set(bm: U256, pos: u8) -> bool {
    let (i, spill) = bit_after(bm, u16::from(pos), true);
    !spill && i == pos
}

/// Ключ mezzanine (tick >> 8) и lobby (tick >> 16).
pub fn mezz_key(t: i32) -> i32 {
    t >> 8
}
pub fn lobby_key(t: i32) -> i32 {
    t >> 16
}

/// lobbyBit (castBitmapIndex), mezzBit, termBit — младшие 8 бит.
fn lobby_bit(t: i32) -> u8 {
    (lobby_key(t) + 128) as u8
}
fn mezz_bit(t: i32) -> u8 {
    (mezz_key(t) & 0xff) as u8
}
fn term_bit(t: i32) -> u8 {
    (t & 0xff) as u8
}

/// bitRelate.
fn relate(bit: u8, up: bool) -> u8 {
    if up { bit } else { 255 - bit }
}

/// uncastBitmapIndex.
fn uncast(x: u8) -> i32 {
    i32::from(x) - 128
}

/// weldLobbyMezzTerm для позиции lobby (uint8).
fn weld(lobby: u8, mezz: u8, term: u8) -> i32 {
    (uncast(lobby) << 16) + (i32::from(mezz) << 8) + i32::from(term)
}

/// pinBitmap: (граничный тик, ушли ли за слово terminus). Ошибка — нет слова.
pub fn pin(r: &Reads, up: bool, start: i32) -> R<(i32, bool)> {
    let bm = r.terminus(mezz_key(start))?;
    let shift = u16::from(relate(term_bit(start), up)) + u16::from(up);
    let (next, trunc) = bit_after(bm, shift, up);
    let spill = if up { trunc } else { !is_set(bm, 0) && trunc };
    let tm = mezz_key(start);
    let tick = if !spill {
        (tm << 8) + i32::from(next)
    } else if up {
        if tm == i32::from(i16::MAX) { TICK_UP } else { (tm + 1) << 8 }
    } else {
        tm << 8
    };
    Ok((tick, spill))
}

/// seekAtTerm.
fn at_term(r: &Reads, lobby: u8, mezz: u8, up: bool) -> R<Option<i32>> {
    let bm = r.terminus((uncast(lobby) << 8) + i32::from(mezz))?;
    let (t, spill) = bit_after(bm, 0, up);
    Ok((!spill).then(|| weld(lobby, mezz, t)))
}

/// seekAtMezz.
fn at_mezz(r: &Reads, lobby: u8, border: u8, up: bool) -> R<Option<i32>> {
    let bm = r.mezzanine(uncast(lobby))?;
    let (m, spill) = bit_after(bm, u16::from(relate(border, up)), up);
    if spill {
        return Ok(None);
    }
    at_term(r, lobby, m, up)
}

/// seekMezzSpill: следующий тик с ликвидностью за границей border.
pub fn seek_spill(r: &Reads, border: i32, up: bool) -> R<i32> {
    let pin = if up { border } else { border - 1 };
    let (lb, mb) = (lobby_bit(pin), mezz_bit(pin));
    if let Some(t) = at_term(r, lb, mb, up)? {
        return Ok(t);
    }
    if let Some(t) = at_mezz(r, lb, mb, up)? {
        return Ok(t);
    }
    if up {
        let mut i = lb.wrapping_add(1);
        while i > 0 {
            if let Some(t) = at_mezz(r, i, 0, true)? {
                return Ok(t);
            }
            i = i.wrapping_add(1);
        }
        return Ok(TICK_UP);
    }
    let mut i = lb.wrapping_sub(1);
    while i < 255 {
        if let Some(t) = at_mezz(r, i, 255, false)? {
            return Ok(t);
        }
        i = i.wrapping_sub(1);
    }
    Ok(TICK_DOWN)
}
