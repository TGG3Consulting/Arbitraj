//! Файл: venues/bsc_dex/pools/net_name.rs
//! Что делает: подпись узла сети площадки для текстов журнала и причин («узел BSC», «узел BASE», «узел ETHEREUM»)
//! вместо зашитого «узел BSC»: тот же код обслуживает площадки DEX разных сетей (решение 435).
//! Кто вызывает: link.rs, pool_fail_note.rs, stale_read.rs и другие тексты пулов.
//! От чего зависит: ctx.rs (dex.chain).
//! Настройки: dex.chain [площадка] — только чтение.

use super::super::ctx::Ctx;

/// Подпись узла сети площадки. Принимает: окружение. Возвращает: «узел <СЕТЬ>» по dex.chain; не задана или пуста —
/// «узел сети площадки». Ошибок нет.
pub fn node(ctx: &Ctx) -> String {
    match ctx.text("dex.chain") {
        Ok(c) if !c.trim().is_empty() => format!("узел {}", c.trim().to_uppercase()),
        _ => "узел сети площадки".into(),
    }
}

/// То же в родительном падеже («у узла BSC»). Принимает: окружение. Возвращает: «узла <СЕТЬ>» или «узла сети
/// площадки». Ошибок нет.
pub fn node_of(ctx: &Ctx) -> String {
    match ctx.text("dex.chain") {
        Ok(c) if !c.trim().is_empty() => format!("узла {}", c.trim().to_uppercase()),
        _ => "узла сети площадки".into(),
    }
}
