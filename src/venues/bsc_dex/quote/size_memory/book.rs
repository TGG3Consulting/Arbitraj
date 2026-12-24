//! Файл: venues/bsc_dex/quote/size_memory/book.rs
//! Что делает: решение 642 — хранилище памяти котировок подбора: по (площадка, кошелёк, монета, сторона) — ОДИН набор
//! входов (Frame) и котировки точных объёмов на нём. Новый набор входов вытесняет прежний целиком; первая запись на новой
//! голове убирает наборы площадки на прошлых головах (номер головы — часть отпечатка: попасть в них уже нельзя). Поэтому
//! в памяти — только точки одного блока; сверх LIMIT точек книга очищается целиком.
//! Точный объём — мантисса и число знаков (1 и 1,0 — разные ключи): ответ из памяти побитово равен расчёту.
//! Кто вызывает: quote/size_memory/mod.rs.
//! От чего зависит: quote/size_memory/stamp.rs, core/types (Quote).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{Quote, TokenTaxes};
use crate::venues::bsc_dex::pools::mids::Mid;

use super::stamp::Stamp;

/// Предел точек на процесс — предохранитель памяти, не торговый параметр (точка — котировка с маршрутом).
const LIMIT: usize = 20_000;

/// Чья котировка: площадка, кошелёк, монета, продажа ли.
pub type Whose = (&'static str, Option<String>, Address, bool);

/// То, что приходит со звонком, а не из памяти адаптера (quote/routing.rs Input и поля Quoting расчёта).
#[derive(PartialEq)]
pub struct Call {
    pub ticker: String,
    pub chain: String,
    pub usdt_ticker: String,
    pub taxes: TokenTaxes,
    pub coin_dec: u8,
    pub usdt_dec: u8,
    pub mids: Vec<(Mid, u8)>,
    pub gas: U256,
    pub plan_gas: Option<U256>,
    /// Цена газа в памяти: (блок, цена) — чаевые пула (exec/tip_gate.rs).
    pub base: Option<(u64, U256)>,
    /// Надбавка Base: постоянная часть и на миллион газа — тариф целиком (node/op_fees.rs Tariff::extra).
    pub tariff: [Option<U256>; 2],
    /// Умный режим; сравнение одиночных пулов; нативная монета; котировка решения; продажа пути.
    pub flags: [bool; 5],
}

/// Все входы одной котировки кроме объёма и стороны.
#[derive(PartialEq)]
pub struct Frame {
    pub stamp: Arc<Stamp>,
    pub call: Call,
}

struct Slot {
    frame: Arc<Frame>,
    points: HashMap<(i128, u32), Arc<Quote>>,
}

type Book = HashMap<Whose, Slot>;

static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(Default::default);

fn book() -> MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Котировка точного объёма на тех же входах; None — нет. Ошибок нет.
pub fn get(w: &Whose, frame: &Frame, qty: Decimal) -> Option<Arc<Quote>> {
    let b = book();
    let s = b.get(w).filter(|s| *s.frame == *frame)?;
    s.points.get(&(qty.mantissa(), qty.scale())).cloned()
}

/// Запоминает котировку (см. шапку). Ошибок нет.
pub fn put(w: Whose, frame: Arc<Frame>, qty: Decimal, q: Quote) {
    let point = ((qty.mantissa(), qty.scale()), Arc::new(q));
    // Вытесненное освобождается после замка.
    let mut gone = Vec::new();
    let mut b = book();
    if let Some(s) = b.get_mut(&w).filter(|s| *s.frame == *frame) {
        s.points.insert(point.0, point.1);
    } else {
        let (venue, head) = (w.0, frame.stamp.head());
        let old: Vec<Whose> = b
            .iter()
            .filter(|(k, s)| k.0 == venue && s.frame.stamp.head() != head)
            .map(|(k, _)| k.clone())
            .collect();
        gone.extend(old.iter().filter_map(|k| b.remove(k)));
        gone.extend(b.insert(
            w,
            Slot {
                frame,
                points: HashMap::from([point]),
            },
        ));
    }
    if b.values().map(|s| s.points.len()).sum::<usize>() > LIMIT {
        gone.extend(b.drain().map(|(_, s)| s));
    }
    drop(b);
}

/// Сколько (наборов, точек) держит память площадки — для сводки и теста вытеснения. Ошибок нет.
pub fn size(venue: &str) -> (usize, usize) {
    let b = book();
    let of = b.iter().filter(|(k, _)| k.0 == venue);
    of.fold((0, 0), |(n, p), (_, s)| (n + 1, p + s.points.len()))
}
