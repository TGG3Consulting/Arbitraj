//! Файл: venues/bsc_dex/check/quoter_noblock.rs
//! Что делает: когда повторять сверку стороны, которая НИ РАЗУ не получила итога, после «не сверено (блок)» (решение
//! 261: голова или чтение пула на ней не удались — итог стороны прежний, check/quoter_pause.rs apply; такая сторона не
//! годна для котировки, quote/select.rs NOT_YET). Пример временного сбоя — «настройки сменились во время чтения —
//! повтор» (settings_epoch.rs: поколение настроек одно на все сети — правка base_dex сдвигает и чтения bsc_dex).
//! Факт кода до правки: такая сторона (глубокая или пропускаемая суммой пробы) — check/quoter_side.rs side_ready = да, и
//! пул сверялся ЗАНОВО на КАЖДОМ сигнале «пул готов» (check/quoter_cycle.rs due_now): голова + полное чтение пула на
//! ней + квотер, хотя ни пул, ни настройки не менялись, — устойчивый сбой (например treble-v4 BNKR на Base) тратил
//! очередь узла класса Background, в которой стоят все ещё не сверенные пулы.
//! Правило: после «не сверено (блок)» стороны без итога пул повторяется по сигналу, только когда сменилось состояние пула
//! (Entry.state_gen) или поколение настроек (Store::generation) с момента попытки; плановый полный проход
//! dex.quoter_check_s сверяет его как прежде. Сторона с итогом сюда не попадает (её итог в силе).
//! Решение 449 (общее правило, settle-startup-locked): и когда сменился номер изменения секретов (разблокировка) —
//! удержание не глушит повтор после ввода пароля. Закрытый ключ узла сюда и не попадает: quoter_block.rs даёт на него
//! Head::Fail с ожиданием secrets_wait::KEY (итог стороны есть — note его не держит), повтор — quoter_cycle.rs по
//! разблокировке.
//! Кто вызывает: check/quoter_cycle.rs.
//! От чего зависит: check/state.rs (pool_arc), check/quoter_block.rs (NOT_CHECKED), pools/registry.rs (entry),
//! pools/listen.rs (Pools).
//! Настройки: нет.

use std::collections::HashMap;

use crate::core::types::{PoolRef, Side};

use super::super::pools::listen::Pools;
use super::quoter_block::NOT_CHECKED;

/// Пулы со стороной без итога после «не сверено (блок)»: (поколение состояния пула, поколение настроек, номер
/// изменения секретов) попытки.
#[derive(Default)]
pub struct Retry {
    held: HashMap<PoolRef, (u64, u64, u64)>,
}

impl Retry {
    /// После сверки пула: есть сторона без итога с заметкой «не сверено (блок)» — запомнить поколения; нет — забыть.
    /// Принимает: пулы, пул. Ошибок нет.
    pub fn note(&mut self, p: &Pools, r: &PoolRef) {
        let facts = p.checks.pool_arc(r);
        let q = &facts.quoter;
        let stuck = [Side::Buy, Side::Sell].into_iter().any(|s| {
            q.side(s).is_none()
                && q.note(s)
                    .as_ref()
                    .is_some_and(|n| n.starts_with(NOT_CHECKED))
        });
        match (stuck, p.reg.entry(r)) {
            (true, Some(e)) => {
                let secrets = crate::secrets::vault::generation();
                self.held.insert(
                    r.clone(),
                    (e.state_gen, p.ctx.settings.generation(), secrets),
                );
            }
            _ => {
                self.held.remove(r);
            }
        }
    }

    /// Ждёт ли пул новых данных: он в списке и с попытки не сменились ни состояние пула, ни поколение настроек, ни
    /// секреты (решение 449). Принимает: пулы, пул. Возвращает: да — повтор по сигналу не нужен. Ошибок нет.
    pub fn waits(&self, p: &Pools, r: &PoolRef) -> bool {
        let Some((state, settings, secrets)) = self.held.get(r) else {
            return false;
        };
        crate::secrets::vault::generation() == *secrets
            && p.ctx.settings.generation() == *settings
            && p.reg.entry(r).is_some_and(|e| e.state_gen == *state)
    }
}
