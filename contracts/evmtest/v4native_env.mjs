// Файл: contracts/evmtest/v4native_env.mjs
// Что делает: решение 584 (Б) — окружение EVM-теста исполнителя v7 (v4native.mjs, v4native_cases.mjs, v4native_flash.mjs):
//   сборка v7 как contracts/build-v7.mjs (strip — код в сети, сверка с out/v7/; без strip — тексты откатов для сценариев),
//   цепь Cancun, WETH9 Ethereum — НАСТОЯЩИЙ код в сети (vendor/weth9-ethereum, keccak = codeHash узла Ethereum, запись З6),
//   ОФИЦИАЛЬНЫЙ PoolManager Uniswap V4 (vendor/v4-core, solc 0.8.26 — как singleton.mjs) или его код в сети Ethereum
//   (opts.net, tests/data/v4native_codes_2026-12-23 — критик 584 В2), пулы с нативной currency0:
//   ETH/USDT (600 USDT за ETH), ETH/COIN (10 COIN за ETH) и ERC-20 USDT/COIN (60 USDT за COIN) с ликвидностью фикстуры
//   fixtures/NativeLp.sol; исполнитель v7 владельца; кодировщики шагов и вызовов; итог обмена по событию Swap менеджера.
// Кто вызывает: contracts/evmtest/v4native*.mjs.
// От чего зависит: lib.mjs, world.mjs, contracts/{ArbExecutorV7, ArbExecutorV6Engine, ArbExecutorV7Native, IPools}.sol,
//   contracts/out/v7/*, contracts/out/v6/ArbExecutorV6Engine.bin-runtime, vendor/v4-core, vendor/weth9-ethereum, fixtures/*.
// Настройки: нет.
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Interface, keccak256, getCreateAddress } from 'ethers';
import { hexToBytes, bytesToHex } from '@ethereumjs/util';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { coder, must, view } = L;
const { E18, OWNER, LP, OTHER, ERC20 } = W;
const DIR = join(L.here, '..');
const FILES = ['ArbExecutorV7.sol', 'ArbExecutorV6Engine.sol', 'ArbExecutorV7Native.sol', 'IPools.sol'];
export const ZERO = '0x' + '00'.repeat(20);
export const UNI_V4 = 19;
export const V4KEY = 'tuple(address,address,uint24,int24,address)';
// WETH9 Ethereum: адрес в сети и keccak256 кода (= codeHash eth_getProof узла, release-big/server-answer-1b.txt п. 31).
export const WETH_AT = '0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2';
export const WETH9_HASH = '0xd0a06b12ac47863b5c7be4185c2deaad1c61557033f56c7d4ea74429cbb25e23';
export const WETH9_CODE = '0x' + readFileSync(join(L.here, 'vendor', 'weth9-ethereum', 'WETH9.runtime.hex'), 'utf8').trim();
export const WETH9_ABI = ['function deposit() payable', 'function withdraw(uint256)', 'function balanceOf(address) view returns (uint256)',
  'function approve(address,uint256) returns (bool)', 'function transfer(address,uint256) returns (bool)'];

/// Сборка v7 как build-v7.mjs. strip — ровно её настройки (код в сети); иначе — те же, но с текстами откатов (логика та же,
/// код длиннее — цепь сценариев без предела EIP-170). Возвращает { front, engine, module } с { abi, bin, runtime }.
export function buildV7(strip) {
  const settings = { optimizer: { enabled: true, runs: 1 }, viaIR: true, evmVersion: 'cancun', metadata: { appendCBOR: false },
    ...(strip ? { debug: { revertStrings: 'strip' } } : {}),
    outputSelection: { '*': { '*': ['abi', 'evm.bytecode.object', 'evm.deployedBytecode.object'] } } };
  const sources = Object.fromEntries(FILES.map((f) => [f, { content: readFileSync(join(DIR, f), 'utf8') }]));
  const out = JSON.parse(L.solc08.compile(JSON.stringify({ language: 'Solidity', sources, settings })));
  const errs = (out.errors ?? []).filter((e) => e.severity === 'error');
  if (errs.length) throw new Error(errs.map((e) => e.formattedMessage).join('\n'));
  const pick = (f, n) => {
    const c = out.contracts[f][n];
    return { abi: c.abi, bin: c.evm.bytecode.object, runtime: c.evm.deployedBytecode.object };
  };
  return { front: pick(FILES[0], 'ArbExecutorV7'), engine: pick(FILES[1], 'ArbExecutorV6Engine'), module: pick(FILES[2], 'ArbExecutorV7Native') };
}

/// Артефакт out/v7/<имя>.<суффикс> (null — файла нет: out/v7 ещё не закоммичен и build-v7.mjs не запускался).
export function pinned(name, suffix) {
  const p = join(DIR, 'out', 'v7', name + '.' + suffix);
  return existsSync(p) ? readFileSync(p, 'utf8').trim() : null;
}
export const v6engine = readFileSync(join(DIR, 'out', 'v6', 'ArbExecutorV6Engine.bin-runtime'), 'utf8').trim();

const remap = [['solmate/', 'lib/solmate/'], ['@openzeppelin/', 'lib/openzeppelin-contracts/']];
const ir = (runs) => ({ optimizer: { enabled: true, runs }, viaIR: true, evmVersion: 'cancun', metadata: { bytecodeHash: 'none' } });
const v4dir = join(L.here, 'vendor', 'v4-core');
export const PM = L.compile(L.solc0826, v4dir, 'src/PoolManager.sol', 'PoolManager', ir(44444444), remap);
export const DRHOOK = L.compile(L.solc0826, v4dir, 'src/test/DeltaReturningHook.sol', 'DeltaReturningHook', ir(44444444), remap);
const fx = (f) => L.compile(L.solc08, join(L.here, 'fixtures'), f + '.sol', f, W.opt);
export const NLP = fx('NativeLp');
export const RH = fx('ReenterHook');
export const NFAKE = fx('NativeFakeManager');

// Критик реализации 584 (В2): коды менеджеров и роутеров из сети (eth_getCode на голове, keccak = запись своего узла).
const NET = join(L.here, '..', '..', 'tests', 'data', 'v4native_codes_2026-12-23');
/// Код из сети сети net по имени записи codes.json: { at (адрес в сети, строчные), code, hash, state (состояние блока) }.
/// Ошибка — исключение: keccak файла ≠ записи.
export function netCode(net, name) {
  const all = JSON.parse(readFileSync(join(NET, net, 'codes.json'), 'utf8'));
  const rec = all['коды'][name];
  const code = '0x' + readFileSync(join(NET, net, rec['файл']), 'utf8').trim();
  if (keccak256(code) !== rec['keccak256_кода']) throw new Error(`${net}/${name}: keccak кода ≠ записи codes.json`);
  return { at: rec['адрес'].toLowerCase(), code, hash: rec['keccak256_кода'], state: all['состояние_на_блоке'] ?? {} };
}

const MIN_TICK = -887220n, MAX_TICK = 887220n; // кратны tickSpacing 60
const LIQ = 10n ** 21n;
const isqrt = (n) => {
  if (n < 2n) return n;
  let x = n, y = (x + 1n) / 2n;
  while (y < x) [x, y] = [y, (y + n / y) / 2n];
  return x;
};
/// sqrtPriceX96 цены «currency1 за currency0» num/den (оба токена — 18 знаков). Ошибок нет.
export const sqrtX96 = (num, den) => isqrt((num << 192n) / den);
export const sort = (a, b) => (BigInt(a) < BigInt(b) ? [a, b] : [b, a]);
export const v4Key = (c0, c1, hooks = ZERO) => [c0, c1, 3000, 60, hooks];
export const uniStep = (pm, key, tin, tout, bps = 10000) => [UNI_V4, pm, tin, tout, bps, coder.encode([V4KEY], [key])];

/// Пул менеджера pm с ценой (num/den) и ликвидностью полного диапазона от фикстуры lp (ETH — value вызова от LP,
/// остаток остаётся у фикстуры).
export async function pool(c, pm, lp, key, num, den, value = 10n ** 24n) {
  await must(c, LP, pm, PM.abi, 'initialize', [key, sqrtX96(num, den)]);
  await must(c, LP, lp, NLP.abi, 'addV4', [pm, key, [MIN_TICK, MAX_TICK, LIQ, '0x' + '00'.repeat(32)]], value);
}

/// Код контракта tmp — на адрес с флагами крючка (биты адреса — флаги, v4-core Hooks.sol L29-L47).
export async function hookAt(c, tmp, hook) {
  await c.sm.putContractCode(L.addr(hook), await c.sm.getContractCode(L.addr(tmp)));
  return hook;
}

/// Код по адресу (hex без 0x). Ошибок нет.
export const code = async (c, a) => bytesToHex(await c.sm.getContractCode(L.addr(a))).slice(2);

/// Окружение: цепь (strict — предел EIP-170, для кода в сети), WETH9 Ethereum, USDT, COIN, PoolManager (opts.net — код из
/// сети Ethereum), три пула,
/// исполнитель v7 сборки art владельца OWNER.
export async function env(art, opts = {}) {
  const c = await L.chain({ strict: opts.strict });
  for (const a of [OWNER, LP, OTHER]) await L.fund(c, a, 10n ** 30n);
  await c.sm.putContractCode(L.addr(WETH_AT), hexToBytes(WETH9_CODE));
  const usdt = await L.deploy(c, LP, ERC20, ['uint256'], [10n ** 30n]);
  const coin = await L.deploy(c, LP, ERC20, ['uint256'], [10n ** 30n]);
  // opts.net — PoolManager Ethereum из сети по его адресу (immutable NoDelegateCall — адрес кода); иначе — vendor-сборка.
  let pm;
  if (opts.net) {
    const n = netCode('ethereum', 'pm_uniswap_v4');
    await c.sm.putContractCode(L.addr(n.at), hexToBytes(n.code));
    pm = n.at;
  } else pm = await L.deploy(c, LP, PM, ['address'], [LP]);
  const lp = await L.deploy(c, LP, NLP);
  for (const t of [usdt, coin]) await must(c, LP, t, ERC20.abi, 'transfer', [lp, 10n ** 27n]);
  const kU = v4Key(ZERO, usdt);
  const kC = v4Key(ZERO, coin);
  const [u0, u1] = sort(usdt, coin);
  const kUC = v4Key(u0, u1);
  await pool(c, pm, lp, kU, 600n, 1n);
  await pool(c, pm, lp, kC, 10n, 1n);
  await pool(c, pm, lp, kUC, u0 === usdt ? 1n : 60n, u0 === usdt ? 60n : 1n);
  for (const t of [usdt, coin]) await must(c, LP, t, ERC20.abi, 'transfer', [OWNER, 10n ** 24n]);
  await must(c, OWNER, WETH_AT, WETH9_ABI, 'deposit', [], 1_000n * E18);
  const ex = await L.deploy(c, OWNER, art.front, ['address'], [WETH_AT]);
  for (const t of [usdt, coin, WETH_AT]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  const eng = getCreateAddress({ from: ex, nonce: 1 });
  const mod = getCreateAddress({ from: ex, nonce: 2 });
  return { c, usdt, coin, pm, lp, kU, kC, kUC, ex, eng, mod, weth: WETH_AT };
}

/// Данные execute / executeNative движка (через фронт — fallback). art — сборка (ABI движка).
export const exe = (art, tin, amt, tout, min, steps, deadline = W.FAR) =>
  new Interface(art.engine.abi).encodeFunctionData('execute', [tin, amt, tout, min, deadline, steps]);

/// Суммы события Swap менеджера (amount0, amount1 — дельта вызывающего: минус — заплатил пулу). abi — ABI менеджера
/// (по умолчанию PoolManager Uniswap V4; Infinity — CLPoolManager / BinPoolManager).
export function swaps(r, pm, abi = PM.abi) {
  const i = new Interface(abi);
  const t = i.getEvent('Swap').topicHash;
  return r.logs.filter((x) => x.address.toLowerCase() === pm.toLowerCase() && x.topics[0] === t)
    .map((x) => i.decodeEventLog('Swap', x.data, x.topics)).map((e) => [BigInt(e.amount0), BigInt(e.amount1)]);
}

/// Пусто ли у адресов: ETH, WETH, USDT, COIN. Ошибок нет.
export async function empty(e, who) {
  for (const a of who) {
    if ((await L.balance(e.c, a)) !== 0n) return false;
    for (const t of [e.weth, e.usdt, e.coin]) if ((await W.bal(e.c, t, a)) !== 0n) return false;
  }
  return true;
}

export const word = (hex) => keccak256(hex);
export { view, coder };
