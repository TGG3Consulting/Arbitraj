// Файл: contracts/evmtest/flash_env.mjs
// Что делает: окружение EVM-теста заёмщика FlashCycle (проект DEX↔DEX, 14.2): сборка FlashCycle.sol теми же настройками,
//   что contracts/build-flash.mjs (сверка с contracts/out/flash/), цепь world.mjs с пределами EIP-170 / EIP-3860 (strict)
//   и исполнителем версии v5 (out/) или v6 (out/v6/), пул-фикстура вида V3 (EvilV3Pool, честный режим, 1:1) для цикла
//   V2 → V3 → V2, ОФИЦИАЛЬНЫЕ кредиторы с базой USDT на балансе: Balancer V2 Vault (balancer-deployments@b55dc2b8
//   v2/tasks/20210418-vault, + Authorizer 20210418), Balancer V3 Vault (как balancerv3.mjs; резерв — пул 50/50),
//   Uniswap V4 PoolManager (v4-core@bea7f6d1) с пулом USDT/COIN, PancakeSwap Infinity Vault (infinity-core@3c5ef1be);
//   развёртывание заёмщика кошельком OWNER (исполнитель создаётся заёмщиком из кода out/ байт в байт), кодировщики
//   займа и вызова flash. Aave V3 и Morpho Blue здесь не разворачиваются (проект 14.2: flash_sim на живом блоке, этап 6).
// Кто вызывает: contracts/evmtest/flash.mjs, flash_cases.mjs.
// От чего зависит: lib.mjs, world.mjs, balancerv3.mjs (vaultOf, poolOf, WPF, LPF, MONTH), contracts/FlashCycle.sol,
//   contracts/out/flash/*, vendor/{balancer-deployments, v4-core, infinity-core}, fixtures/{EvilV3Pool, SingletonLp,
//   TaxToken, FlashFakeLender, FlashShortRepay}.sol.
// Настройки: нет.

import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Interface, getCreateAddress } from 'ethers';
import { bytesToHex } from '@ethereumjs/util';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import { vaultOf, poolOf, WPF, LPF, MONTH } from './balancerv3.mjs';

const { coder, must, view } = L;
const { E18, OWNER, LP, ERC20 } = W;
export const KIND = { aave_v3: 0, balancer_v2: 1, balancer_v3: 2, uniswap_v4: 3, morpho_blue: 4, pancake_infinity: 5 };
// Настройки сборки — ровно contracts/build-flash.mjs.
const flashOpt = { optimizer: { enabled: true, runs: 200 }, viaIR: true, evmVersion: 'cancun', metadata: { appendCBOR: false } };
export const FLASH = L.compile(L.solc08, join(L.here, '..'), 'FlashCycle.sol', 'FlashCycle', flashOpt);
export const FI = new Interface(FLASH.abi);
const outFlash = (s) => readFileSync(join(L.here, '..', 'out', 'flash', 'FlashCycle.' + s), 'utf8').trim();
export const pinned = { bin: outFlash('bin'), runtime: outFlash('bin-runtime') };
export const v6 = L.artifact('out/v6');
export const v6engine = readFileSync(join(L.here, '..', 'out', 'v6', 'ArbExecutorV6Engine.bin-runtime'), 'utf8').trim();

const remap = [['solmate/', 'lib/solmate/'], ['@openzeppelin/', 'lib/openzeppelin-contracts/']];
const ir = (runs) => ({ optimizer: { enabled: true, runs }, viaIR: true, evmVersion: 'cancun', metadata: { bytecodeHash: 'none' } });
const PM = L.compile(L.solc0826, join(L.here, 'vendor', 'v4-core'), 'src/PoolManager.sol', 'PoolManager', ir(44444444), remap);
const VINF = L.compile(L.solc0826, join(L.here, 'vendor', 'infinity-core'), 'src/Vault.sol', 'Vault', ir(25666), remap);
const fx = (f) => L.compile(L.solc08, join(L.here, 'fixtures'), f + '.sol', f, W.opt);
export const LPC = fx('SingletonLp');
export const TAX = fx('TaxToken');
export const FAKE = fx('FlashFakeLender');
export const SHORT = fx('FlashShortRepay');
const hh = (p) => {
  const j = JSON.parse(readFileSync(join(L.here, 'vendor', 'balancer-deployments', p), 'utf8'));
  return { abi: j.abi, bin: j.bytecode.slice(2) };
};
const VAULT2 = hh('v2/tasks/20210418-vault/artifact/Vault.json');
const AUTH2 = hh('v2/tasks/20210418-authorizer/artifact/Authorizer.json');
// ProtocolFeesCollector (создаётся конструктором Vault V2): balancer-v2-monorepo pkg/vault/contracts/ProtocolFeesCollector.sol.
export const PFC = ['function getActionId(bytes4) view returns (bytes32)', 'function setFlashLoanFeePercentage(uint256)',
  'function getFlashLoanFeePercentage() view returns (uint256)'];
export const V4KEY = 'tuple(address,address,uint24,int24,address)';
const Q96 = 2n ** 96n;

const sort = (a, b) => (BigInt(a) < BigInt(b) ? [a, b] : [b, a]);

/// Мир заёмщика: art — артефакт исполнителя (W.out — v5, v6). Возвращает мир world.mjs + кредиторы, пул V3, заёмщик,
/// его исполнитель, шаги прибыльного цикла USDT → COIN (V2) → WBNB (V3) → USDT (V2) и обратного (убыточного).
export async function flashWorld(art) {
  const e = await W.world(art, { strict: true });
  const { c, w, usdt, coin } = e;
  const evil = await L.deploy(c, LP, W.EVIL, ['address', 'address', 'uint8'], [coin, w, 0]);
  await must(c, LP, w, W.WETH.abi, 'transfer', [evil, 100n * E18]);
  await must(c, LP, coin, ERC20.abi, 'transfer', [evil, 100n * E18]);
  // У кошелька 0 базы (И12): всё USDT кошелька — поставщику.
  await must(c, OWNER, usdt, ERC20.abi, 'transfer', [LP, await W.bal(c, usdt, OWNER)]);
  const auth2 = await L.deploy(c, LP, AUTH2, ['address'], [LP]);
  const bv2 = await L.deploy(c, LP, VAULT2, ['address', 'address', 'uint256', 'uint256'], [auth2, w, 0n, 0n]);
  const bv3 = await vaultOf(c);
  const wpf = await L.deploy(c, LP, WPF, ['address', 'uint32', 'string', 'string'], [bv3, 4n * 12n * MONTH, 'f', 'p']);
  const lp3 = await L.deploy(c, LP, LPF);
  for (const t of [usdt, coin]) await must(c, LP, t, ERC20.abi, 'transfer', [lp3, 100_000n * E18]);
  await poolOf(c, bv3, wpf, lp3, usdt, coin, 10_000n * E18, 1);
  const pm = await L.deploy(c, LP, PM, ['address'], [LP]);
  const inf = await L.deploy(c, LP, VINF);
  for (const v of [bv2, pm, inf]) await must(c, LP, usdt, ERC20.abi, 'transfer', [v, 10_000n * E18]);
  const creation = '0x' + art.bin + coder.encode(['address'], [w]).slice(2);
  const fl = await L.deploy(c, OWNER, FLASH, ['bytes'], [creation]);
  const fex = getCreateAddress({ from: fl, nonce: 1 });
  const lenders = { balancer_v2: bv2, balancer_v3: bv3, uniswap_v4: pm, pancake_infinity: inf };
  const up = [W.v2Step(e.pairCU, usdt, coin), W.v3Step(evil, coin, w), W.v2Step(e.pair, w, usdt)];
  const down = [W.v2Step(e.pair, usdt, w), W.v3Step(evil, w, coin), W.v2Step(e.pairCU, coin, usdt)];
  return { ...e, evil, auth2, bv2, bv3, pm, inf, fl, fex, lenders, up, down, lp3 };
}

/// Пул Uniswap V4 USDT/COIN (комиссия 0,3 %, шаг 60, без крючка) с ликвидностью от фикстуры SingletonLp. Возвращает ключ.
export async function v4Pool(e) {
  const { c, usdt, coin, pm } = e;
  const [c0, c1] = sort(usdt, coin);
  const key = [c0, c1, 3000, 60, '0x' + '00'.repeat(20)];
  const lp = await L.deploy(c, LP, LPC);
  for (const t of [usdt, coin]) await must(c, LP, t, ERC20.abi, 'transfer', [lp, 100_000n * E18]);
  await must(c, LP, pm, PM.abi, 'initialize', [key, Q96]);
  await must(c, LP, lp, LPC.abi, 'addV4', [pm, key, [-887220n, 887220n, 10n ** 22n, '0x' + '00'.repeat(32)]]);
  return key;
}

/// Данные flash: займ [вид, кредитор, токен, сумма, maxFee, срок], execCall, minProfit, чаевые.
export const flashData = (loan, execCall, minProfit = 0n, tipTo = '0x' + '00'.repeat(20), tipWei = 0n) =>
  FI.encodeFunctionData('flash', [loan, execCall, minProfit, tipTo, tipWei]);
export const loan = (kind, lender, token, amount, maxFee = 0n, deadline = W.FAR) => [kind, lender, token, amount, maxFee, deadline];

/// Событие CycleDone заёмщика в итоге вызова: { lender, token, amount, fee, profit } или null.
export function cycleDone(r, fl) {
  const t = FI.getEvent('CycleDone').topicHash;
  const l = r.logs.find((x) => x.address.toLowerCase() === fl.toLowerCase() && x.topics[0] === t);
  if (!l) return null;
  const a = FI.parseLog(l).args;
  return { lender: a.lender, token: a.token, amount: a.amount, fee: a.fee, profit: a.profit };
}

/// Код счёта (hex без 0x). Балансы токенов и натива по списку счетов — для проверки «на заёмщике и исполнителе пусто».
export async function code(c, a) {
  return bytesToHex(await c.sm.getContractCode(L.addr(a))).slice(2);
}
export async function dust(e, who) {
  let s = 0n;
  for (const a of who) {
    for (const t of [e.usdt, e.coin, e.w]) s += await W.bal(e.c, t, a);
    s += await L.balance(e.c, a);
  }
  return s;
}
export const word = (r) => BigInt(coder.decode(['uint256'], r.ret)[0]);
export { view };
