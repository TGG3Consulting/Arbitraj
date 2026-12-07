// Файл: ui/src/lib/pmmDeploy.js (решение 511).
// Что делает: сверяет карточку CREATE PmmExecutor (ui/src/assets/pmm-bsc.json — ElfomoFi и LunarBase одним модулем)
//   с настройками выбранного DEX и проверяет рынки в сети перед отправкой и после размещения.
// Кто вызывает: lib/walletDeployment.js (loadPlan / checkMarket), components/MarketModuleDeploy.svelte.
// От чего зависит: uniswapV1Deploy.js (runtimeKeccak). Настройки: dex.evm_chain_id, dex.native_wrapped [площадка],
//   dex.kind, dex.pmm_pool, dex.vault, dex.pmm_counter, dex.pmm_base_tokens, dex.module_runtime_hashes [DEX].
import {runtimeKeccak} from './uniswapV1Deploy.js';

const implementationSlot = '0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc';
const digest = /^0x[0-9a-f]{64}$/;
const sha = /^[0-9a-f]{64}$/;
const address = /^0x[0-9a-f]{40}$/;
const same = (x, y) => typeof x === 'string' && typeof y === 'string' && x.toLowerCase() === y.toLowerCase();
export const pmmKind = (kind) => ['elfomofi', 'elfomofi_module', 'lunarbase', 'lunarbase_module'].includes(kind);

/// Принимает настройки DEX (current() карточки) и карточку. Возвращает карточку. Ошибки: расхождение сети, рынка,
/// хранилища, встречной монеты, монет, допустимого runtime или кода создания.
export async function loadPmm(settings, plan, hashCode) {
  if (plan.kind !== 'pmm_executor' || !Number.isInteger(plan.chainId) || ![plan.elfomo, plan.vault, plan.lunar,
      plan.counter, plan.wrapped, plan.lunarImplementation].every(a => address.test(a)) || !digest.test(plan.runtimeKeccak) ||
      !digest.test(plan.elfomoHash) || !digest.test(plan.lunarProxyHash) || !digest.test(plan.lunarImplementationHash) ||
      !sha.test(plan.creationSha256) || !sha.test(plan.runtimeSha256) || !plan.bases?.every(a => address.test(a)))
    throw Error('Карточка размещения PmmExecutor не распознана.');
  const bases = settings.pmmBases ?? [];
  const elfomo = settings.kind?.startsWith('elfomofi');
  const roleOk = elfomo
    ? same(settings.pmmPool, plan.elfomo) && same(settings.vault, plan.vault) && bases.length > 0 &&
      bases.every(b => plan.bases.some(p => same(p, b)))
    : same(settings.pmmPool, plan.lunar) && bases.length === 1 && same(bases[0], plan.wrapped);
  if (!pmmKind(settings.kind) || String(settings.chainId) !== String(plan.chainId) || !same(settings.wrapped, plan.wrapped) ||
      !same(settings.pmmCounter, plan.counter) || !roleOk || !settings.hashes?.some(h => same(h, plan.runtimeKeccak)))
    throw Error('Сеть, рынок, хранилище, монеты или допустимый runtime PmmExecutor в настройках отличаются от карточки.');
  if (await hashCode(plan.data) !== plan.creationSha256) throw Error('Код создания PmmExecutor изменился.');
  return plan;
}

/// Сверяет на каноническом блоке код роутера ElfomoFi, код прокси LunarBase и его реализацию EIP-1967.
export async function checkPmm(provider, plan, at) {
  if (at?.requireCanonical !== true || !digest.test(at.blockHash)) throw Error('Требуется канонический блок сети.');
  const get = (method, params) => provider.request({method, params});
  const [router, proxy, slot, implementation] = await Promise.all([
    get('eth_getCode', [plan.elfomo, at]), get('eth_getCode', [plan.lunar, at]),
    get('eth_getStorageAt', [plan.lunar, implementationSlot, at]), get('eth_getCode', [plan.lunarImplementation, at])]);
  if (runtimeKeccak(router) !== plan.elfomoHash || runtimeKeccak(proxy) !== plan.lunarProxyHash ||
      !same(slot?.slice(-40), plan.lunarImplementation.slice(2)) || runtimeKeccak(implementation) !== plan.lunarImplementationHash)
    throw Error('Код роутера ElfomoFi, пула LunarBase или его реализация в сети изменились.');
}
