// Файл: ui/src/lib/moduleDeploy.js
// Что делает: решение 610 — размещение модулей рынка кошельком бота: виды DEX, у которых бот размещает модуль сам
// (список — src/venues/bsc_dex/exec/module/code.rs SPECS, их совпадение проверяет тест сборки), и предел цены газа
// (wei ↔ Gwei строкой, без потери точности); стоимость размещения при этом пределе — costOf.
// Кто вызывает: components/{BotModuleDeploy, DexFamilies}.svelte, pages/Allowances.svelte.
export const BOT_MODULES = ['nabla_module', 'brownfi_v2_module', 'brownfi_v3_module', 'clober_v1_module', 'lighter_v1_module',
  'mangrove_module', 'launch_o1_wrapped'];

/** Целое число младших единиц → число с n знаками после запятой, без потери точности. */
const units = (v, n) => {
  const w = String(v).padStart(n + 1, '0');
  return `${w.slice(0, -n)}.${w.slice(-n)}`.replace(/\.?0+$/, '');
};

/** wei → Gwei. */
export const toGwei = (wei) => units(wei, 9);

/** wei → нативная монета сети (18 знаков). */
export const toCoin = (wei) => units(wei, 18);

/** Gwei → wei; null — не число или больше 9 знаков после запятой. */
export const toWei = (g) => {
  const m = /^(\d+)(?:[.,](\d{1,9}))?$/.exec(String(g).trim());
  return m ? BigInt(m[1] + (m[2] ?? '').padEnd(9, '0')).toString() : null;
};

/** Стоимость не больше: лимит газа × предел + плата L1 (null — её нет), в нативной монете. null — предел не число. */
export const costOf = (gas, gwei, l1) => {
  const cap = toWei(gwei);
  return cap ? toCoin(BigInt(gas) * BigInt(cap) + BigInt(l1 ?? 0)) : null;
};
