//! Файл: venues/bsc_dex/check/probe_note.rs
//! Что делает: решение 687 — почему проба пула не дала газ и налоги: причина этого пула — строкой подробностей на экране
//! «Монеты» (pools/pool_note.rs), пока следующая проба не пройдёт. Раньше у пула стояло только «газ: не измерен», а причина
//! (нет источника встречного токена, не задан модуль, откат, нет шага у исполнителя) уходила в общий вердикт монеты и
//! пропадала, если другой пул монеты измерился. На расчёт и допуск пула не влияет.
//! Кто вызывает: check/taxes.rs (run — вокруг пробы каждого пула).
//! От чего зависит: check/facts_use.rs (Acc), pools/pool_note.rs, ctx.rs.
//! Настройки: нет.

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::pools::pool_note;
use super::facts_use::Acc;

/// Вид заметки пула.
pub const PROBE: &str = "probe";

/// Сколько причин отказа уже собрано у монеты: откаты, «налоги пула не измерены», помехи, настройки.
pub struct Mark([usize; 4]);

/// Отметка перед пробой пула. Ошибок нет.
pub fn mark(a: &Acc) -> Mark {
    Mark([a.failed.len(), a.unmeasured.len(), a.env.len(), a.config.len()])
}

/// Причина, добавленная после отметки (у одного пула — не больше одной). None — проба прошла. Ошибок нет.
pub fn since(a: &Acc, m: &Mark) -> Option<String> {
    let [failed, unmeasured, env, config] = m.0;
    let text = |l: &[String], n: usize| l.get(n).cloned();
    text(&a.failed, failed)
        .or_else(|| text(&a.unmeasured, unmeasured))
        .or_else(|| text(&a.env, env))
        .or_else(|| a.config.get(config).map(|c| format!("не задана настройка: {}", c.0)))
}

/// Пишет причину пробы пула после отметки или снимает прежнюю. Принимает: окружение, пул, итоги монеты, отметку. Ошибок нет.
pub fn write(ctx: &Ctx, r: &PoolRef, a: &Acc, m: &Mark) {
    match since(a, m) {
        Some(why) => {
            pool_note::set(ctx, r, PROBE, 0, format!("проба пула не прошла: {why}"));
        }
        None => pool_note::clear(ctx, r, PROBE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_of_this_pool_only() {
        let mut a = Acc { env: vec!["прежний пул".into()], ..Default::default() };
        let m = mark(&a);
        assert_eq!(since(&a, &m), None, "проба прошла — причины нет");
        a.env.push("нет другого пула с WETH".into());
        assert_eq!(since(&a, &m).as_deref(), Some("нет другого пула с WETH"));
        let m = mark(&a);
        a.config.push(("dex.router".into(), None));
        assert_eq!(since(&a, &m).as_deref(), Some("не задана настройка: dex.router"));
        let m = mark(&a);
        a.failed.push("откат".into());
        assert_eq!(since(&a, &m).as_deref(), Some("откат"));
    }
}
