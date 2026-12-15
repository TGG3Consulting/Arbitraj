//! Файл: replay/book_shadow.rs
//! Что делает: «тень» стакана изменений core/window_book.rs Book — чтобы сохранить его в контрольную точку внутри окна
//! и восстановить ТОЧНО (Book закрытый, без Serialize/Clone; код бота не меняется). Состояние Book — одно из трёх:
//! (1) достоверен: уровни (levels) + версия, ожидающих нет; (2) полного ещё не было: уровней и версии нет, ждущие —
//! все изменения по порядку; (3) разрыв версий: уровни и версия ДО кадра разрыва + ждущие (первый — кадр разрыва).
//! Тень следит за ok/версией по ответу Book::apply и копит ждущие изменения, пока стакан недостоверен; уровни до
//! разрыва берёт перед кадром, который даст разрыв (условие — как Book::change). Восстановление — только через
//! публичный Book::apply: (1) полный(levels, версия); (2) ждущие по порядку; (3) полный(уровни, версия) + ждущие.
//! Проверка при сохранении: восстановленный Book совпадает с исходным по Debug-тексту (все поля) — иначе точка не
//! пишется (walk_save.rs). Расхождение тени с Book (broken) — точка не пишется.
//! Кто вызывает: replay/book_state.rs (step), replay/walk_save.rs.
//! От чего зависит: core/window_book.rs (Book, BookAt), core/types (PriceLevel, TapView).
//! Настройки: нет.

use serde::{Deserialize, Serialize};

use crate::core::types::{PriceLevel, TapView};
use crate::core::window_book::{Book, BookAt};

type Levels = (Vec<PriceLevel>, Vec<PriceLevel>);

/// Тень Book (см. шапку).
#[derive(Default)]
pub(super) struct Shadow {
    ok: bool,
    ver: Option<i64>,
    /// Уровни и версия до кадра разрыва (состояние 3).
    base: Option<(Levels, Option<i64>)>,
    wait: Vec<TapView>,
    gap: bool,
    broken: bool,
}

/// Сохранённое состояние Book.
#[derive(Serialize, Deserialize)]
pub(super) struct BookSave {
    ok: bool,
    ver: Option<i64>,
    levels: Option<Levels>,
    base: Option<(Levels, Option<i64>)>,
    wait: Vec<TapView>,
}

impl Shadow {
    /// Перед Book::apply: будет ли разрыв (как Book::change) — тогда уровни до него. Ошибок нет.
    pub(super) fn before(&mut self, v: &TapView, b: &Book) {
        self.gap = false;
        let TapView::Diff { full, from, to, .. } = v else {
            return;
        };
        if *full || !self.ok {
            return;
        }
        let stale = matches!((self.ver, to), (Some(c), Some(t)) if *t <= c);
        let gap = matches!((self.ver, from), (Some(c), Some(f)) if *f > c + 1);
        if !stale && gap {
            self.gap = true;
            self.base = b.levels().map(|l| (l, self.ver));
            if self.base.is_none() {
                self.broken = true;
            }
        }
    }

    /// После Book::apply: ответ Book (ok, версия) и ждущие. Ошибок нет.
    pub(super) fn after(&mut self, v: TapView, at: Option<BookAt>) {
        let Some(at) = at else {
            self.broken = true;
            return;
        };
        let full = matches!(v, TapView::Diff { full: true, .. });
        if full {
            self.wait.clear();
            self.base = None;
        } else if !self.ok {
            self.wait.push(v);
        } else if self.gap {
            self.wait = vec![v];
        }
        if full {
            // Полный стакан сбрасывает всё; недостоверен после него (разрыв в ждущих) — состояние не снять.
            self.broken = !at.ok;
        } else if at.ok != (self.ok && !self.gap) {
            self.broken = true;
        }
        self.ok = at.ok;
        self.ver = at.version;
        self.gap = false;
    }

    /// Что делает: сохранить. Принимает: сам Book. Возвращает: None — тень разошлась или проверка не прошла. Ошибок нет.
    pub(super) fn save(&self, b: &Book) -> Option<BookSave> {
        if self.broken {
            return None;
        }
        let s = BookSave {
            ok: self.ok,
            ver: self.ver,
            levels: if self.ok { Some(b.levels()?) } else { None },
            base: self.base.clone(),
            wait: self.wait.clone(),
        };
        let (r, _) = restore(&s);
        (format!("{r:?}") == format!("{b:?}")).then_some(s)
    }
}

/// Что делает: Book и тень из сохранённого (см. шапку). Ошибок нет.
pub(super) fn restore(s: &BookSave) -> (Book, Shadow) {
    let full = |(bids, asks): Levels, to| TapView::Diff {
        bids,
        asks,
        full: true,
        from: None,
        to,
    };
    let mut b = Book::default();
    if let Some(l) = &s.levels {
        b.apply(&full(l.clone(), s.ver), 0);
    } else if let Some((l, v)) = &s.base {
        b.apply(&full(l.clone(), *v), 0);
    }
    for w in &s.wait {
        b.apply(w, 0);
    }
    let sh = Shadow {
        ok: s.ok,
        ver: s.ver,
        base: s.base.clone(),
        wait: s.wait.clone(),
        gap: false,
        broken: false,
    };
    (b, sh)
}
