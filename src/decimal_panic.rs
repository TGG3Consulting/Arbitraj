//! Файл: decimal_panic.rs. Первый отказ умножения rust_decimal в Linux-релизе.
//! main устанавливает обработчик один раз. Нормальный расчёт и отправка его не вызывают.
//! Источники: unwind ABI Linux, ELF entrypoint и AT_ENTRY.
//! Настроек нет. В stderr попадают только адреса инструкций относительно ELF и SHA сборки.

use std::ffi::c_void;
use std::fmt::Write as _;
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
            && info
                .location()
                .is_some_and(|location| location.file().contains("rust_decimal"))
            && !captured.swap(true, Ordering::Relaxed)
        {
            let frames = stack_addresses();
            let commit = option_env!("GITHUB_SHA").unwrap_or("unknown");
            let _ = writeln!(
                std::io::stderr().lock(),
                "decimal.multiply_overflow git={commit} {frames}"
            );
        }
    }));
}

// _Unwind_Backtrace/_Unwind_GetIP: Itanium ABI, Level I, Linux unwind.h.
// В поставляемом статическом musl ELF эти символы предоставляет unwind runtime Rust.
unsafe extern "C" {
    fn _Unwind_Backtrace(
        callback: extern "C" fn(*mut c_void, *mut c_void) -> i32,
        data: *mut c_void,
    ) -> i32;
    fn _Unwind_GetIP(context: *mut c_void) -> usize;
}

// Фиксированный бюджет одной диагностической строки, включая кадры обработчика паники.
#[derive(Default)]
struct Stack {
    addresses: [usize; 32],
    used: usize,
}

/// ABI вызывает функцию синхронно, передаёт текущий валидный context и наш Stack.
/// _URC_NORMAL_STOP (4) прекращает обход после заполнения, _URC_NO_REASON (0) продолжает.
extern "C" fn collect(context: *mut c_void, data: *mut c_void) -> i32 {
    // SAFETY: только stack_addresses передаёт указатель на локальный Stack,
    // обход синхронный и держит единственную изменяемую ссылку в течение callback.
    let stack = unsafe { &mut *data.cast::<Stack>() };
    let Some(slot) = stack.addresses.get_mut(stack.used) else {
        return 4;
    };
    // SAFETY: context предоставлен действующим unwinder для этого вызова.
    let ip = unsafe { _Unwind_GetIP(context) };
    if let Some(call) = ip.checked_sub(1) {
        *slot = call;
        stack.used += 1;
    }
    0
}

/// Известный символ в ELF сохраняет возможность локализации даже без procfs.
#[unsafe(export_name = "arb_decimal_panic_anchor")]
#[inline(never)]
fn stack_addresses() -> String {
    let mut stack = Stack::default();
    // SAFETY: callback берёт Stack только на время синхронного обхода.
    unsafe { _Unwind_Backtrace(collect, (&raw mut stack).cast()) };
    let bias = load_bias();
    let anchor = stack_addresses as *const () as usize;
    let mut result = String::from(if bias.is_some() {
        "elf_pcs="
    } else {
        "anchor_deltas="
    });
    for (position, address) in stack.addresses[..stack.used].iter().enumerate() {
        if position != 0 {
            result.push(',');
        }
        if let Some(base) = bias {
            // glibc может показать чужой модуль. В статическом arb адреса принадлежат одному ELF.
            let _ = write!(result, "0x{:x}", address.wrapping_sub(base));
        } else {
            // signed decimal: к значению символа arb_decimal_panic_anchor из nm прибавить эту дельту.
            let _ = write!(result, "{}", address.wrapping_sub(anchor) as isize);
        }
    }
    result
}

/// Смещение ELF при загрузке, в том числе при ASLR: AT_ENTRY минус e_entry
/// (System V ABI ELF header, Linux getauxval(3)). Ошибка procfs переключает запись на адреса относительно якоря.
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
                assert!(
                    std::panic::catch_unwind(|| multiply_for_diagnostic(Decimal::MAX)).is_err()
                );
            }
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "decimal_panic::tests::decimal_overflow_retains_caller_and_default_hook",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("RUST_BACKTRACE", "0")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(stderr.contains("unrelated control"), "{stderr}");
        assert_eq!(
            stderr.matches("Multiplication overflowed").count(),
            2,
            "{stderr}"
        );
        let entries = stderr
            .lines()
            .filter(|l| l.contains("decimal.multiply_overflow"))
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 1, "{stderr}");
        let (_, addresses) = entries[0].split_once(" elf_pcs=").expect("Linux ELF stack");
        assert!(
            addresses.split(',').all(|pc| pc
                .strip_prefix("0x")
                .and_then(|v| usize::from_str_radix(v, 16).ok())
                .is_some_and(|v| v != 0)),
            "{stderr}"
        );
    }
}
