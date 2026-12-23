// Файл: contracts/evmtest/v4native_inf.mjs
// Что делает: решение 584, дополнение И (В1 = А владельца) — шаги INF_CL / INF_BIN исполнителя v7 по пулам PancakeSwap
//   Infinity с нативной currency0 (BNB) на ОФИЦИАЛЬНЫХ Vault / CLPoolManager / BinPoolManager (vendor/infinity-core, solc
//   0.8.26 — как singleton.mjs) или их КОДАХ В СЕТИ BSC (net — tests/data/v4native_codes_2026-12-23, критик 584 В2) и
//   НАСТОЯЩЕМ коде WBNB BSC (vendor/wbnb-bsc); ликвидность — fixtures/NativeLp.sol:
//   I1) CL и Bin: покупка BNB (USDT → WBNB: take(0) → deposit) и продажа (WBNB → USDT: WBNB.withdraw шлёт BNB фронту
//       стипендией 2300 газа → fallback → receive движка) — на коде в сети и на сборке с текстами: получено = выход события
//       Swap менеджера, списано = вход, minOut + 1 — откат, на фронте / движке / модуле BNB, WBNB, USDT, COIN = 0;
//   I2) круг USDT →(CL нативный)→ BNB →(Bin нативный)→ USDT — два нативных шага подряд, одна доля;
//   I3) ERC-20 пул INF_CL на v7 идёт движком (модуль откатил бы «native»);
//   I4) lockAcquired с нативными данными: посторонний — «pool» (модуль), модуль напрямую — «pool», короткие данные — «pool»
//       (движок); токены шага не валюты ключа — модуль «key».
//   Займ BSC (кредитор Infinity + шаг Infinity того же Vault) — v4native_flash.mjs.
// Кто вызывает: contracts/evmtest/v4native.mjs.
// От чего зависит: lib.mjs, world.mjs, v4native_env.mjs, vendor/infinity-core, vendor/wbnb-bsc, fixtures/NativeLp.sol.
// Настройки: нет.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Interface, keccak256, getCreateAddress } from 'ethers';
import { hexToBytes } from '@ethereumjs/util';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as N from './v4native_env.mjs';

const { check, must, coder } = L;
const { E18, OWNER, LP, OTHER, ERC20 } = W;
export const INF_CL = 20, INF_BIN = 21;
export const INFKEY = 'tuple(address,address,address,address,uint24,bytes32)';
export const WBNB_AT = '0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c';
const WBNB_HASH = '0xb7d84205eaaf83ce7b3940c6beaad6d22790255e34a9a2b486aa8cdfff118fe6';
export const WBNB_CODE = '0x' + readFileSync(join(L.here, 'vendor', 'wbnb-bsc', 'WBNB.runtime.hex'), 'utf8').trim();
const remap = [['solmate/', 'lib/solmate/'], ['@openzeppelin/', 'lib/openzeppelin-contracts/']];
const ir = (runs) => ({ optimizer: { enabled: true, runs }, viaIR: true, evmVersion: 'cancun', metadata: { bytecodeHash: 'none' } });
const infdir = join(L.here, 'vendor', 'infinity-core');
export const VAULT = L.compile(L.solc0826, infdir, 'src/Vault.sol', 'Vault', ir(25666), remap);
export const CLPM = L.compile(L.solc0826, infdir, 'src/pool-cl/CLPoolManager.sol', 'CLPoolManager', ir(25666), remap);
export const BINPM = L.compile(L.solc0826, infdir, 'src/pool-bin/BinPoolManager.sol', 'BinPoolManager', ir(25666), remap);
const MIN_TICK = -887220n, MAX_TICK = 887220n;
const ACTIVE = 2n ** 23n; // бин цены 1 (BinPoolManager: id 2^23)
const word = (x) => '0x' + x.toString(16).padStart(64, '0');
export const infKey = (c0, c1, pm, bin) => [c0, c1, N.ZERO, pm, 3000, word((bin ? 10n : 60n) << 16n)];
export const infStep = (kind, vault, key, tin, tout, bps = 10000) => [kind, vault, tin, tout, bps, coder.encode([INFKEY], [key])];

/// Ликвидность Bin вокруг активного бина (LiquidityConfigurations.sol: [0,24) id, [24,88) доля Y, [88,152) доля X).
function binMint(amount) {
  const part = E18 / 6n;
  const cfg = [];
  for (let d = -5n; d <= 5n; d++) {
    cfg.push(word(((d >= 0n ? part : 0n) << 88n) | ((d <= 0n ? part : 0n) << 24n) | (ACTIVE + d)));
  }
  return [cfg, word((amount << 128n) | amount), word(0n)];
}

/// Нативные пулы CL (BNB/USDT, price USDT за BNB) и Bin (BNB/USDT, цена 1) и ERC-20 CL USDT/COIN (coin — не null) у
/// Vault vault (регистрация менеджеров — владелец Vault LP). Возвращает { clpm, binpm, kc, kb, ke }.
export async function infPools(c, vault, lp, usdt, coin, value, price = 600n, mgrs = null) {
  const clpm = mgrs ? mgrs.clpm : await L.deploy(c, LP, CLPM, ['address'], [vault]);
  const binpm = mgrs ? mgrs.binpm : await L.deploy(c, LP, BINPM, ['address'], [vault]);
  if (!mgrs) for (const m of [clpm, binpm]) await must(c, LP, vault, VAULT.abi, 'registerApp', [m]);
  const kc = infKey(N.ZERO, usdt, clpm, false);
  await must(c, LP, clpm, CLPM.abi, 'initialize', [kc, N.sqrtX96(price, 1n)]);
  await must(c, LP, lp, N.NLP.abi, 'addCl', [vault, kc, [MIN_TICK, MAX_TICK, 10n ** 21n, word(0n)]], value);
  const kb = infKey(N.ZERO, usdt, binpm, true);
  await must(c, LP, binpm, BINPM.abi, 'initialize', [kb, ACTIVE]);
  await must(c, LP, lp, N.NLP.abi, 'addBin', [vault, kb, binMint(1_000n * E18)], value);
  let ke = null;
  if (coin) {
    const [u0, u1] = N.sort(usdt, coin);
    ke = infKey(u0, u1, clpm, false);
    await must(c, LP, clpm, CLPM.abi, 'initialize', [ke, N.sqrtX96(u0 === usdt ? 1n : 60n, u0 === usdt ? 60n : 1n)]);
    await must(c, LP, lp, N.NLP.abi, 'addCl', [vault, ke, [MIN_TICK, MAX_TICK, 10n ** 21n, word(0n)]], 0n);
  }
  return { clpm, binpm, kc, kb, ke };
}

/// Критик 584 (В2): Vault, CLPoolManager, BinPoolManager — коды в сети BSC по их адресам (immutable vault менеджеров = этот
/// Vault). Хранилище пусто (владелец = 0): состояние блока записи — менеджеры зарегистрированы в Vault, maxBinStep — ставится
/// вызовом владельца от адреса 0 (только в EVM-тесте). Возвращает { vault, clpm, binpm }.
export async function netManagers(c) {
  const [v, cl, bin] = ['vault_infinity', 'clpoolmanager', 'binpoolmanager'].map((n) => N.netCode('bsc', n));
  for (const n of [v, cl, bin]) await c.sm.putContractCode(L.addr(n.at), hexToBytes(n.code));
  for (const m of [cl, bin]) await must(c, N.ZERO, v.at, VAULT.abi, 'registerApp', [m.at]);
  await must(c, N.ZERO, bin.at, BINPM.abi, 'setMaxBinStep', [bin.state['BinPoolManager.maxBinStep()']]);
  return { vault: v.at, clpm: cl.at, binpm: bin.at };
}

/// Окружение BSC: WBNB (код в сети), USDT, COIN, Vault + менеджеры (net — коды в сети, иначе vendor), пулы, исполнитель v7.
async function env(art, strict, net) {
  const c = await L.chain({ strict });
  for (const a of [OWNER, LP, OTHER]) await L.fund(c, a, 10n ** 30n);
  await c.sm.putContractCode(L.addr(WBNB_AT), hexToBytes(WBNB_CODE));
  const usdt = await L.deploy(c, LP, ERC20, ['uint256'], [10n ** 30n]);
  const coin = await L.deploy(c, LP, ERC20, ['uint256'], [10n ** 30n]);
  const m = net ? await netManagers(c) : null;
  const vault = m ? m.vault : await L.deploy(c, LP, VAULT);
  const lp = await L.deploy(c, LP, N.NLP);
  for (const t of [usdt, coin]) await must(c, LP, t, ERC20.abi, 'transfer', [lp, 10n ** 27n]);
  const p = await infPools(c, vault, lp, usdt, coin, 10n ** 24n, 600n, m);
  for (const t of [usdt, coin]) await must(c, LP, t, ERC20.abi, 'transfer', [OWNER, 10n ** 24n]);
  await must(c, OWNER, WBNB_AT, N.WETH9_ABI, 'deposit', [], 1_000n * E18);
  const ex = await L.deploy(c, OWNER, art.front, ['address'], [WBNB_AT]);
  for (const t of [usdt, coin, WBNB_AT]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  const eng = getCreateAddress({ from: ex, nonce: 1 });
  const mod = getCreateAddress({ from: ex, nonce: 2 });
  return { c, usdt, coin, vault, lp, ex, eng, mod, weth: WBNB_AT, ...p };
}

/// Один шаг: пробный (выход), minOut + 1 — откат, настоящий; событие Swap менеджера mgr и пустота исполнителя.
async function one(e, art, step, tin, tout, amt, zf, mgr, abi, tag) {
  const { c, ex } = e;
  await c.sm.checkpoint();
  const t = await L.call(c, OWNER, ex, N.exe(art, tin, amt, tout, 0n, [step]));
  const tb = await W.bal(c, tout, OWNER);
  await c.sm.revert();
  check(t.ok, `${tag}: пробный обмен прошёл (${t.reason ?? 'ok'})`);
  const before = await W.bal(c, tout, OWNER);
  const exp = tb - before;
  const bad = await L.call(c, OWNER, ex, N.exe(art, tin, amt, tout, exp + 1n, [step]));
  check(!bad.ok, `${tag}: minOut + 1 — откат (${bad.reason ?? 'без текста'})`);
  const inB = await W.bal(c, tin, OWNER);
  const r = await L.call(c, OWNER, ex, N.exe(art, tin, amt, tout, exp, [step]));
  check(r.ok, `${tag}: обмен прошёл (газ ${r.gas})`);
  const got = (await W.bal(c, tout, OWNER)) - before;
  const ev = N.swaps(r, mgr, abi);
  check(ev.length === 1, `${tag}: одно событие Swap менеджера`);
  const [a0, a1] = ev[0];
  const [evIn, evOut] = zf ? [-a0, a1] : [-a1, a0];
  check(got === evOut && got > 0n && inB - (await W.bal(c, tin, OWNER)) === amt && evIn === amt, `${tag}: получено ${got} = выход события Swap, списано = вход = сумма`);
  check(await N.empty(e, [ex, e.eng, e.mod]), `${tag}: на фронте, движке и модуле BNB / WBNB / USDT / COIN = 0`);
}

/// I1–I4 на сборке art (strict — код в сети с пределом EIP-170; reasons — проверять тексты откатов).
export async function infinity(art, strict, label, net = false) {
  const e = await env(art, strict, net);
  const { c, ex, vault, usdt, coin, weth, clpm, binpm, kc, kb, ke } = e;
  check(keccak256(WBNB_CODE) === WBNB_HASH, `${label}: обёртка — код WBNB BSC (${WBNB_CODE.length / 2 - 1} байт)`);
  for (const [name, kind, key, mgr, abi] of [['CL', INF_CL, kc, clpm, CLPM.abi], ['Bin', INF_BIN, kb, binpm, BINPM.abi]]) {
    await one(e, art, infStep(kind, vault, key, usdt, weth), usdt, weth, 60n * E18, false, mgr, abi, `${label} I1 ${name} покупка BNB`);
    await one(e, art, infStep(kind, vault, key, weth, usdt), weth, usdt, E18 / 10n, true, mgr, abi, `${label} I1 ${name} продажа BNB (WBNB.withdraw → фронт, 2300 газа)`);
  }
  const loop = [infStep(INF_CL, vault, kc, usdt, weth), infStep(INF_BIN, vault, kb, weth, usdt)];
  const r = await L.call(c, OWNER, ex, N.exe(art, usdt, 60n * E18, usdt, 0n, loop));
  check(r.ok && (await N.empty(e, [ex, e.eng, e.mod])), `${label} I2: круг USDT → BNB (CL) → USDT (Bin) прошёл, на исполнителе пусто (газ ${r.gas})`);
  const [u0] = N.sort(usdt, coin);
  await one(e, art, infStep(INF_CL, vault, ke, usdt, coin), usdt, coin, 60n * E18, u0 === usdt, clpm, CLPM.abi, `${label} I3 ERC-20 INF_CL на v7 — движком`);
  if (strict) return;
  const F = new Interface(['function lockAcquired(bytes)']);
  const data = coder.encode(['uint8', 'address', 'address', 'uint256', 'address', 'bytes'], [INF_CL, weth, usdt, E18, OWNER, coder.encode([INFKEY], [kc])]);
  for (const [who, to, text] of [[OTHER, ex, 'посторонний → фронт → модуль'], [OTHER, e.mod, 'модуль напрямую']]) {
    const x = await L.call(c, who, to, F.encodeFunctionData('lockAcquired', [data]));
    check(!x.ok && x.reason === 'pool', `${label} I4: lockAcquired с нативным ключом, ${text} — «pool»`);
  }
  const short = await L.call(c, OTHER, ex, F.encodeFunctionData('lockAcquired', ['0x']));
  check(!short.ok && short.reason === 'pool', `${label} I4: lockAcquired с короткими данными — движку, «pool»`);
  const key = await L.call(c, OWNER, ex, N.exe(art, weth, E18, coin, 0n, [infStep(INF_CL, vault, kc, weth, coin)]));
  check(!key.ok && key.reason === 'key', `${label} I4: BNB → COIN по ключу BNB/USDT — модуль «key»`);
}
