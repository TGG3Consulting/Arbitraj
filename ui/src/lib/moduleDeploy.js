// Файл: ui/src/lib/moduleDeploy.js
// Что делает: решение 610 — размещение модулей рынка кошельком бота: виды DEX, у которых бот размещает модуль сам
// (список — src/venues/bsc_dex/exec/module/code.rs SPECS, их совпадение проверяет тест сборки), и предел цены газа
// (wei ↔ Gwei строкой, без потери точности); стоимость размещения при этом пределе — costOf.
// Кто вызывает: components/{BotModuleDeploy, ModuleReserve, DexFamilies}.svelte, pages/Allowances.svelte.
export const BOT_MODULES = ['nabla_module', 'brownfi_v2_module', 'brownfi_v3_module', 'clober_v1_module', 'lighter_v1_module',
  'mangrove_module', 'launch_o1_wrapped', 'ethervista_v5', 'ring_few_v5'];

/** Решения 704, 705: вид до размещения модуля → вид с модулем. Такая DEX торгует и без модуля, но не в кругах исполнителя. */
export const BEFORE_MODULE = { ethervista_native: 'ethervista_v5', ring_few_v2: 'ring_few_v5' };

/** Есть ли у вида карточка модуля, который размещает кошелёк бота. */
export const hasModule = (kind) => BOT_MODULES.includes(kind) || Object.hasOwn(BEFORE_MODULE, kind ?? '');

/** Адрес записанного модуля: до размещения dex.router — не модуль (у Ring это официальный роутер; он же стоит в dex.router и
 *  dex.quoter, если запись размещения оборвалась, — решение 707). */
export const placedModule = (kind, router, quoter) =>
  Object.hasOwn(BEFORE_MODULE, kind ?? '') || (kind === 'ring_few_v5' && router && router.toLowerCase() === quoter?.toLowerCase()) ? undefined : router;

/** Модуль с запасом ETH (решение 704): роутер EtherVista берёт плату за продажу вперёд. */
export const hasReserve = (kind) => kind === 'ethervista_v5';

/** Показывать ли запас: модуль записан — и тогда, когда вид вернули к прежнему (решение 707): деньги на модуле остались. */
export const reserveShown = (kind, router) => !!router && (hasReserve(kind) || hasReserve(BEFORE_MODULE[kind]));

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

/** Нативная монета сети → wei; null — не число, ноль или больше 18 знаков после запятой. */
export const coinToWei = (v) => {
  const m = /^(\d+)(?:[.,](\d{1,18}))?$/.exec(String(v).trim());
  const w = m ? BigInt(m[1] + (m[2] ?? '').padEnd(18, '0')) : 0n;
  return w > 0n ? w.toString() : null;
};

/** Стоимость не больше: лимит газа × предел + плата L1 (null — её нет), в нативной монете. null — предел не число. */
export const costOf = (gas, gwei, l1) => {
  const cap = toWei(gwei);
  return cap ? toCoin(BigInt(gas) * BigInt(cap) + BigInt(l1 ?? 0)) : null;
};
