//! Файл: decimal_panic.rs. Первый отказ умножения rust_decimal в Linux-релизе.
//! main устанавливает обработчик один раз. Нормальный расчёт и отправка его не вызывают.
//! Источники: стандартный backtrace Rust, ELF entrypoint и Linux AT_ENTRY.
//! Настроек нет. В stderr попадают только название функции, смещение в ELF и SHA сборки.

use std::backtrace::Backtrace;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Дополняет штатное сообщение паники, в том числе при перехвате паники задачей.
/// Один снимок на процесс ограничивает нагрузку при серии одинаковых отказов.
pub(super) fn install() {
    let previous = std::panic::take_hook();
    let captured = AtomicBool::new(false);
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if info.payload_as_str() == Some("Multiplication overflowed")
            && info.location().is_some_and(|location| location.file().contains("rust_decimal"))
            && !captured.swap(true, Ordering::Relaxed)
        {
            let trace = format!("{:#}", Backtrace::force_capture());
            let frames = project_frames(&trace);
            let commit = option_env!("GITHUB_SHA").unwrap_or("unknown");
            let _ = writeln!(std::io::stderr().lock(), "decimal.multiply_overflow git={commit} {frames}");
        }
    }));
}

/// Первый кадр проекта после оператора и его вызывающий. В оптимизированном коде
/// elf+ пригоден для addr2line -ifC -e arb.debug. От адреса возврата вычитается
/// один байт, чтобы адрес остался внутри вызывающей инструкции (x86_64 musl).
fn project_frames(trace: &str) -> String {
    let bias = load_bias();
    let mut frames = Vec::new();
    let mut raw = Vec::new();
    let mut after_panic = false;
    let mut pc = None;
    for line in trace.lines() {
        let frame = match line.split_once(" - ") {
            Some((prefix, name)) => {
                pc = prefix.split_whitespace().last().and_then(|v| v.strip_prefix("0x"))
                    .and_then(|v| usize::from_str_radix(v, 16).ok())
                    .and_then(|ip| ip.checked_sub(bias?)?.checked_sub(1));
                if after_panic && raw.len() < 4 && let Some(elf) = pc {
                    raw.push(format!("0x{elf:x}"));
                }
                name.trim()
            }
            None => line.trim(), // Дополнительный inline-символ использует PC физического кадра.
        };
        after_panic |= frame.contains("core::panicking::panic_fmt") || frame.contains("rust_decimal::");
        if !after_panic || !frame.contains("arb::") || frame.starts_with("at ") {
            continue;
        }
        frames.push(match pc {
            Some(elf) => format!("{frame}@elf+{elf:#x}"),
            None => frame.to_owned(),
        });
        if frames.len() == 2 {
            break;
        }
    }
    let mut frames = frames.into_iter();
    match (frames.next(), frames.next()) {
        (Some(first), Some(next)) => format!("caller={first} parent={next}"),
        (Some(first), None) => format!("caller={first}"),
        _ => format!("caller=unresolved elf_pcs={}", raw.join(",")),
    }
}

/// Смещение ELF при загрузке, в том числе при ASLR: AT_ENTRY минус e_entry
/// (System V ABI ELF header, Linux getauxval(3)). Ошибка procfs оставляет имя кадра.
fn load_bias() -> Option<usize> {
    use std::io::{Seek, SeekFrom};
    let width = size_of::<usize>();
    let auxv = std::fs::read("/proc/self/auxv").ok()?;
    let entry = auxv.chunks_exact(width * 2).find_map(|item| {
        let (key, value) = item.split_at(width);
        let key = usize::from_ne_bytes(key.try_into().ok()?);
        let value = usize::from_ne_bytes(value.try_into().ok()?);
        (key == 9).then_some(value)
    })?;
    let mut exe = std::fs::File::open("/proc/self/exe").ok()?;
    exe.seek(SeekFrom::Start(24)).ok()?;
    let mut bytes = [0; size_of::<usize>()];
    exe.read_exact(&mut bytes).ok()?;
    entry.checked_sub(usize::from_ne_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    /// Сохраняет именованного вызывающего в оптимизированном ELF для сверки метки hook.
    #[inline(never)]
    fn multiply_for_diagnostic(input: Decimal) -> Decimal {
        std::hint::black_box(inline_multiply(input))
    }

    /// В релизном CI addr2line обязан восстановить эту строку и встроенный вызов.
    #[inline(always)]
    fn inline_multiply(input: Decimal) -> Decimal {
        input * std::hint::black_box(Decimal::TWO)
    }

    /// Отдельный Linux-процесс: реальное переполнение Decimal дважды, обычная паника,
    /// штатное перехватывание и один адрес вызывающего при выключенном RUST_BACKTRACE.
    #[test]
    fn decimal_overflow_retains_caller_and_default_hook() {
        const CHILD: &str = "ARB_TEST_DECIMAL_PANIC_CHILD";
        if std::env::var_os(CHILD).is_some() {
            super::install();
            assert!(std::panic::catch_unwind(|| panic!("unrelated control")).is_err());
            for _ in 0..2 {
                assert!(std::panic::catch_unwind(|| multiply_for_diagnostic(Decimal::MAX)).is_err());
            }
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "decimal_panic::tests::decimal_overflow_retains_caller_and_default_hook", "--nocapture"])
            .env(CHILD, "1")
            .env("RUST_BACKTRACE", "0")
            .output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(stderr.contains("unrelated control"), "{stderr}");
        assert_eq!(stderr.matches("Multiplication overflowed").count(), 2, "{stderr}");
        let entries = stderr.lines().filter(|l| l.contains("decimal.multiply_overflow")).collect::<Vec<_>>();
        assert_eq!(entries.len(), 1, "{stderr}");
        assert!(entries[0].contains("multiply_for_diagnostic") && entries[0].contains("@elf+0x"), "{stderr}");
    }
}
