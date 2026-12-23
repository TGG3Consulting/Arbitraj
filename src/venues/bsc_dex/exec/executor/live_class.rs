//! Файл: venues/bsc_dex/exec/executor/live_class.rs
//! Что делает: решение 400 (t185) — класс шага исполнителя v3 для приёмки на живых пулах: номер вида шага контракта
//! (kind.rs: UNI_V4 = 19, INF_CL = 20, INF_BIN = 21; решение 441 — BALANCER_V3 = 23) и крючок пула (без крючка, с крючком, Infinity Stable); все классы
//! и их имена для интерфейса (вынесено из live_rule.rs: файл был больше 200 строк).
//! Кто вызывает: exec/executor/{live_rule, live_row, live_proof}.rs, тесты (через реэкспорт live_rule).
//! От чего зависит: нет.
//! Настройки: нет.

/// Крючок пула класса.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Hook {
    /// hooks ключа = 0.
    Without,
    /// Любой ненулевой крючок (кроме пула Infinity Stable).
    With,
    /// Infinity Stable — пул в крючке пула CL (шаг INF_CL); в summary.json — строка с полем `"stable": true`.
    Stable,
    /// Решение 584: пул с нативной currency0 (адрес 0) без крючка — шаг через модуль исполнителя v7; в summary.json —
    /// строка с полем `"native": true` и hooks = 0.
    Native,
}

/// Класс шага: номер вида шага контракта (kind.rs: UNI_V4 = 19, INF_CL = 20, INF_BIN = 21) и крючок.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Class {
    pub kind: u8,
    pub hook: Hook,
}

/// Все классы шагов пулов менеджеров исполнителя v3 (виды шага контракта 19–21; Infinity Stable — только вид 20).
/// Решение 441 (ревью, п. 2): + шаг BALANCER_V3 = 23 (хранилище Vault V3, v4) — запрещён, пока запись симуляции на
/// живых пулах его не примет (крючок ключа у шага нет — класс только «без крючка»).
/// Решение 584: + класс «19 нативный без крючка» (Uniswap V4 с currency0 = 0, модуль v7) — у v3–v6 записей с такими
/// строками нет: класс не принят. Дополнение И: + «20 нативный без крючка» и «21 нативный без крючка» (Infinity CL / Bin
/// с currency0 = 0, модуль v7).
pub const CLASSES: [Class; 11] = [
    Class {
        kind: 19,
        hook: Hook::Without,
    },
    Class {
        kind: 19,
        hook: Hook::With,
    },
    Class {
        kind: 20,
        hook: Hook::Without,
    },
    Class {
        kind: 20,
        hook: Hook::With,
    },
    Class {
        kind: 20,
        hook: Hook::Stable,
    },
    Class {
        kind: 21,
        hook: Hook::Without,
    },
    Class {
        kind: 21,
        hook: Hook::With,
    },
    Class {
        kind: 23,
        hook: Hook::Without,
    },
    Class {
        kind: 19,
        hook: Hook::Native,
    },
    Class {
        kind: 20,
        hook: Hook::Native,
    },
    Class {
        kind: 21,
        hook: Hook::Native,
    },
];

impl Class {
    /// Имя класса для интерфейса и причин. Ошибок нет.
    pub fn label(self) -> String {
        let name = match self.kind {
            19 => "Uniswap V4",
            20 => "Infinity CL",
            21 => "Infinity Bin",
            23 => "Balancer V3",
            _ => "вид ?",
        };
        match self.hook {
            Hook::Without => format!("{name} (вид {}) без крючка", self.kind),
            Hook::With => format!("{name} (вид {}) с крючком", self.kind),
            Hook::Stable => format!("Infinity Stable (вид {})", self.kind),
            Hook::Native => format!("{name} (вид {}) нативный без крючка", self.kind),
        }
    }
}
