# LunarBase: смена реализации 25.12.2026 (Base и BSC)

Записи живых сетей для сверки по правилу решения 628. Решение 663: профили и карточка переведены на них, принято владельцем 25.12.2026.
Проверка — tests/lunarbase_impl_1225.rs. Реализации:

| Сеть | Блок смены | Было | Стало |
|---|---|---|---|
| BSC | 141396312 | 0x2758d49432714c2adfefb1af91c64cda1fe48b19 | 0x4046295187f5cdda911e6dd9d5364c372aa6d918 |
| Base | 75039356 | 0x10fb1fb9b2958f61f42c426bc63853f1c69c8274 | 0x9142f81f70b4dfc46378d1f2a5f520813d7174fe |

- base.json, bsc.json — scripts/record_lunarbase_impl.py (обмены только после смены, прежняя и новая на одном состоянии, модуль);
- tips.json — scripts/record_lunarbase_tip.py (порог чаевых);
- rules.json, code.json — scripts/record_lunarbase_rules.py (кому отказ, с кого больше; коды реализаций и их трёх библиотек; сменилась одна).
