//! Файл: replay/book_unsorted.rs
//! Что делает: стакан биржи, у которой время кадров в файле окна где-то УБЫВАЕТ, — инкрементально (15.12.2026). До
//! этого book_walk.rs на каждую точку звал core/window_at.rs books_before: разбор ВСЕХ строк окна с начала на каждую
//! точку (точек × строк — квадратично; на окнах 100+ МБ — сутки). Теперь кадры биржи уже разобраны (book_walk.rs Walk::new),
//! запросы идут по возрастанию времени. books_before применяет кадры биржи с временем строго раньше момента в ПОРЯДКЕ
//! ФАЙЛА. Между запросами q1 < q2 добавляются кадры с временем в [q1, q2). Если номера всех новых кадров больше
//! номера любого уже применённого — порядок файла объединения = старые, затем новые по номеру: шаг вперёд точен.
//! Иначе (поздний в файле кадр с ранним временем) — состояние с нуля по кадрам биржи с временем < момента в порядке
//! файла (без повторного разбора JSON). Тот же результат, что books_before, в обоих случаях.
//! Кто вызывает: replay/book_walk.rs.
//! От чего зависит: replay/book_walk.rs (Frame, State, step).
//! Настройки: нет.

use crate::core::types::VenueId;
use crate::core::window_at::Decode;

use super::book_walk::{Frame, State, step};

/// Позиция прохода биржи с неупорядоченным временем: номера кадров по времени (устойчиво), курсор, наибольший номер
/// применённого кадра.
pub(super) struct Order {
    by_ns: Vec<usize>,
    cur: usize,
    hi: Option<usize>,
    /// Сколько раз состояние пересобиралось с нуля (для замеров/тестов).
    pub(super) rebuilds: u64,
}

impl Order {
    /// Что делает: порядок по времени кадров. Ошибок нет.
    pub(super) fn new(frames: &[Frame]) -> Order {
        let mut by_ns: Vec<usize> = (0..frames.len()).collect();
        by_ns.sort_by_key(|&i| frames[i].recv_ns);
        Order {
            by_ns,
            cur: 0,
            hi: None,
            rebuilds: 0,
        }
    }

    /// Что делает: довести состояние до момента `before_ns` (кадры строго раньше). Запрос раньше предыдущего —
    /// сначала. Ошибок нет.
    pub(super) fn advance(
        &mut self,
        frames: &[Frame],
        st: &mut State,
        v: &VenueId,
        before_ns: i64,
        decode: Decode<'_>,
    ) {
        if st.last_ns.is_some_and(|l| before_ns < l) {
            *st = State::default();
            self.cur = 0;
            self.hi = None;
        }
        st.last_ns = Some(before_ns);
        let mut new = vec![];
        while let Some(&i) = self.by_ns.get(self.cur) {
            if frames[i].recv_ns >= before_ns {
                break;
            }
            new.push(i);
            self.cur += 1;
        }
        if new.is_empty() {
            return;
        }
        new.sort_unstable();
        if self.hi.is_none_or(|h| new[0] > h) {
            for &i in &new {
                step(st, v, &frames[i], decode);
            }
            self.hi = new.last().copied();
            return;
        }
        // Поздний в файле кадр с ранним временем — с нуля в порядке файла.
        self.rebuilds += 1;
        super::progress::REBUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *st = State::default();
        st.last_ns = Some(before_ns);
        for (i, f) in frames.iter().enumerate() {
            if f.recv_ns < before_ns {
                step(st, v, f, decode);
                self.hi = Some(i);
            }
        }
    }
}
