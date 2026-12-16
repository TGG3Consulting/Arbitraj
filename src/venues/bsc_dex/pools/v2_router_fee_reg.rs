//! Файл: venues/bsc_dex/pools/v2_router_fee_reg.rs
//! Что делает: решение 560 — запись комиссии пары по роутеру в реестр пулов и книгу найденных комиссий
//! (pools/v2_router_fee.rs). Всё — под замком записи реестра (Registry::update / put_observed), порядок замков
//! «реестр → книга». Функции:
//! overlay_router_fee — наложение в put_observed, единственном месте, где запись кладётся целиком (перечитывание пула
//! кладёт копию, снятую до чтения, и без наложения стёрло бы найденную комиссию). Книга пуста — ничего (одно атомарное
//! чтение); пула в книге нет — ничего; есть, и запись — простая пара V2 — fee_pips = книга; есть, а запись перестала
//! быть простой парой V2 (сменили dex.kind) — книга забывает пул. Registry::update наложения не делает: события пула
//! комиссию простой пары V2 не трогают, а писать её через update в обход функций этого файла нельзя (сторож —
//! tests/v2_fee_router_560/registry.rs).
//! set_router_fee — доказанная комиссия одним update, пять исходов (Set). Порядок по блоку: в книге остаётся
//! доказательство с большим блоком; итог не зависит от порядка завершения двух задач сверки (переподписка).
//! drop_router_fee — источник комиссии DEX перестал быть fixed: найденная снимается; пула в книге нет — ни одной
//! записи в реестр.
//! set_source_fee — комиссия пары из проверки справочника (pools/index_watch.rs): пустая найденную не стирает, своя
//! комиссия пары снимает найденную.
//! pass — решение прохода refresh_fees по одному пулу: пул в книге, а источник fixed или настройка не читается —
//! ничего (ошибка чтения настройки найденную комиссию не стирает).
//! Кто вызывает: pools/registry.rs (overlay_router_fee), check/quoter_fee.rs (set_router_fee), pools/index_watch.rs
//! (set_source_fee, pass), pools/v2_router_fee.rs (router_fee — экран); тесты.
//! От чего зависит: registry.rs (Registry, Entry), v2_router_fee.rs (Book, Found, plain, source), verify.rs
//! (fee_method), ctx.rs.
//! Настройки: dex.v2_fee_source, dex.v2_fee_method [DEX] (только чтение — через source и fee_method).

use crate::core::types::{Pool, PoolRef};

use super::super::ctx::Ctx;
use super::registry::{Entry, Registry};
use super::v2_router_fee::{Found, Source, plain, source};
use super::verify;

/// Исход записи доказанной комиссии (set_router_fee).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// Записано в книгу и запись реестра: в книге не было пула или была другая комиссия с меньшим блоком. `was` —
    /// прежняя найденная комиссия (None — была общая DEX).
    Written { was: Option<u32> },
    /// Уже такая: в книге та же комиссия с блоком не больше нового — в книге обновлён блок.
    Same,
    /// В книге доказательство не старше: блок в книге больше, или блок тот же, а комиссия другая. Ничего не записано.
    Newer(Found),
    /// Пула нет в реестре (снят во время доказательства). Ничего не записано.
    Gone,
    /// Запись пула больше не простая пара V2. Ничего не записано.
    Unfit,
}

/// Решение прохода refresh_fees по одному пулу (pass).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pass {
    /// Пара идёт на чтение своей комиссии с пары (источник pool с заданным методом).
    pub read: bool,
    /// Снятая найденная комиссия (источник DEX прочитан и не fixed) — для журнала.
    pub dropped: Option<u32>,
}

impl Registry {
    /// Найденная комиссия пула из книги (без замка реестра). None — пула в книге нет. Ошибок нет.
    pub fn router_fee(&self, r: &PoolRef) -> Option<Found> {
        self.router_fees.get(r)
    }

    /// Наложение найденной комиссии на запись, которую кладёт put_observed (см. шапку). Зовётся под замком записи
    /// реестра, до расчёта поколения состояния. Принимает: кладущуюся запись. Ошибок нет.
    pub(super) fn overlay_router_fee(&self, e: &mut Entry) {
        let Some(f) = self.router_fees.get(&e.pool.reference) else {
            return;
        };
        if plain(e) {
            e.pool.fee_pips = Some(f.pips);
        } else {
            self.router_fees.remove(&e.pool.reference);
        }
    }

    /// Записывает доказанную комиссию пары (см. шапку). Принимает: пул, комиссию и блок доказательства. Возвращает:
    /// исход и, если записано и запись достоверна, копию пула для ядра (снята под тем же замком). Ошибок нет.
    pub fn set_router_fee(&self, r: &PoolRef, new: Found) -> (Set, Option<Pool>) {
        let book = &self.router_fees;
        let out = self.update(r, |e| {
            if !plain(e) {
                return (Set::Unfit, None);
            }
            match book.get(r) {
                Some(old) if old.pips == new.pips && old.block <= new.block => {
                    book.put(r, new);
                    // Запись уже с этой комиссией (отражение книги); присваивание того же значения её не меняет.
                    e.pool.fee_pips = Some(new.pips);
                    (Set::Same, None)
                }
                Some(old) if old.block >= new.block => (Set::Newer(old), None),
                old => {
                    book.put(r, new);
                    e.pool.fee_pips = Some(new.pips);
                    let was = old.map(|o| o.pips);
                    (Set::Written { was }, e.valid.then(|| e.pool.clone()))
                }
            }
        });
        out.unwrap_or((Set::Gone, None))
    }

    /// Снимает найденную комиссию пула: книга забывает пул, fee_pips записи — None. Пула в книге нет — ничего не
    /// пишется, update не зовётся. Принимает: пул. Возвращает: снятую комиссию. Ошибок нет.
    pub fn drop_router_fee(&self, r: &PoolRef) -> Option<u32> {
        self.router_fees.get(r)?;
        let book = &self.router_fees;
        let out = self.update(r, |e| {
            let was = book.remove(r)?;
            e.pool.fee_pips = None;
            Some(was.pips)
        });
        out.flatten()
    }

    /// Комиссия пары из проверки справочника — в запись (см. шапку): пустая при пуле в книге — не трогать (быстрый
    /// выход без замка реестра, решает проверка внутри update); иначе книга забывает пул и пишется комиссия из
    /// проверки. Принимает: пул, комиссию из проверки. Возвращает: снятую найденную комиссию, если была. Ошибок нет.
    pub fn set_source_fee(&self, r: &PoolRef, fee: Option<u32>) -> Option<u32> {
        let book = &self.router_fees;
        if fee.is_none() && book.get(r).is_some() {
            return None;
        }
        let out = self.update(r, |e| {
            if fee.is_none() && book.get(r).is_some() {
                return None;
            }
            e.pool.fee_pips = fee;
            book.remove(r).map(|f| f.pips)
        });
        out.flatten()
    }
}

/// Решение прохода refresh_fees по одному пулу пары V2 (см. шапку). Пул в книге: источник fixed или не читается —
/// ничего, ни одной записи в реестр; источник прочитан и не fixed — найденная комиссия снимается. Дальше — как до
/// решения 560: источник «своя у пары» с методом — пара идёт на чтение, иначе своя комиссия пары снимается.
/// Принимает: окружение, реестр, копию записи пула. Возвращает: Pass. Ошибок нет.
pub fn pass(ctx: &Ctx, reg: &Registry, e: &Entry) -> Pass {
    let r = &e.pool.reference;
    // Источник читается, только если пул в книге: книга пуста — одно атомарное чтение, как до решения 560.
    let dropped = match reg.router_fee(r).map(|_| source(ctx, e.family)) {
        None => None,
        Some(Source::Own) => reg.drop_router_fee(r),
        Some(Source::Fixed | Source::Unknown) => {
            return Pass {
                read: false,
                dropped: None,
            };
        }
    };
    let read = verify::fee_method(ctx, e.family).ok().flatten().is_some();
    if !read && dropped.is_none() && e.pool.fee_pips.is_some() {
        reg.set_source_fee(r, None);
    }
    Pass { read, dropped }
}
