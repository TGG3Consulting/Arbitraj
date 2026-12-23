// Файл: ui/src/lib/moduleDeploy.js
// Что делает: решение 610 — размещение модулей рынка кошельком бота: виды DEX, у которых бот размещает модуль сам
// (список — src/venues/bsc_dex/exec/module/code.rs SPECS, их совпадение проверяет тест сборки), и предел цены газа
// (wei ↔ Gwei строкой, без потери точности).
// Кто вызывает: components/{BotModuleDeploy, DexFamilies}.svelte, pages/Allowances.svelte.
export const BOT_MODULES = ['nabla_module', 'brownfi_v2_module', 'brownfi_v3_module', 'clober_v1_module', 'lighter_v1_module',
  'mangrove_module', 'launch_o1_wrapped'];

/** wei → Gwei. */
export const toGwei = (wei) => {
  const w = String(wei).padStart(10, '0');
  return `${w.slice(0, -9)}.${w.slice(-9)}`.replace(/\.?0+$/, '');
};

/** Gwei → wei; null — не число или больше 9 знаков после запятой. */
export const toWei = (g) => {
  const m = /^(\d+)(?:[.,](\d{1,9}))?$/.exec(String(g).trim());
  return m ? BigInt(m[1] + (m[2] ?? '').padEnd(9, '0')).toString() : null;
};
