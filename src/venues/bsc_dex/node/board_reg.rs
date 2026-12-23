//! Файл: venues/bsc_dex/node/board_reg.rs
//! Что делает: решение 582 (часть E) — запись очереди узла площадки DEX в доску ожидания шлюза (gateway/wait_board.rs):
//! сторож расчётов ядра (core/calc_pulse.rs) берёт снимок очереди (ждущие и старейшее ожидание по классам) для правила
//! R5 и текста тревоги и пинает её (звонок всем ждущим, И7) — без знания адаптера. Пересоздание площадки заменяет
//! запись (по id).
//! Кто вызывает: venues/bsc_dex/mod.rs (BscDex::new — рыночный контекст площадки).
//! От чего зависит: ctx.rs (Ctx.pace, venue), node/queue.rs (Pace::snapshot, kick), gateway/wait_board.rs.
//! Настройки: нет.

use std::sync::Arc;

use crate::gateway::wait_board::{self, Board, QueueSnap};

use super::super::ctx::Ctx;
use super::queue::Pace;

/// Очередь узла как доска ожидания.
struct NodeBoard(Pace);

impl Board for NodeBoard {
    fn snapshot(&self) -> QueueSnap {
        self.0.snapshot()
    }

    fn kick(&self) {
        self.0.kick();
    }
}

/// Записать очередь узла площадки контекста. Принимает: рыночный контекст площадки. Ошибок нет.
pub fn register(ctx: &Ctx) {
    wait_board::put(&ctx.venue().0, Arc::new(NodeBoard(ctx.pace.clone())));
}
