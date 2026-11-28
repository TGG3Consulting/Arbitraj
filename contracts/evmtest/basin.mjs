// Файл: contracts/evmtest/basin.mjs
// Что делает: T488-03 — шаг BASIN (29) исполнителя ArbExecutor v5 с ОФИЦИАЛЬНЫМ кодом Basin: BeanstalkFarms/Basin@ecf69233
//   (src/Well.sol, src/Aquifer.sol, src/functions/ConstantProduct2.sol и их импорты; OpenZeppelin v4.9.3 — подмодули
//   lib/openzeppelin-contracts@fd81a96f и lib/openzeppelin-contracts-upgradeable@3d4c0d57) — vendor/basin, файлы без
//   изменений, хеши — vendor/SHA256SUMS. Сборка — solc 0.8.37 (pragma ^0.8.20), foundry.toml: optimizer, runs 200,
//   remappings.txt: oz/, ozu/. Скважина — как в сети: Aquifer.boreWell(реализация Well, неизменяемые данные
//   LibWellConstructor.encodeWellImmutableData — aquifer, число токенов, функция, длина данных, число насосов, токены;
//   Well.init(имя, символ)), функция скважины ConstantProduct2 (насосов нет: шаг их не касается — _updatePumps при нуле
//   насосов только читает резервы, Well.sol L560-L585). Ликвидность — Well.addLiquidity. Котировка — Well.getSwapOut.
//   S1) обе стороны на коде contracts/out/ (предел EIP-170, без текстов откатов) и на сборке с текстами: владелец получил
//       ровно getSwapOut = amountOut события Swap скважины, списано ровно amountIn, на исполнителе пусто, разрешение
//       исполнителя скважине после шага 0; minOut + 1 — откат (у сборки с текстами — «minOut»);
//   S2) двумя долями (50 % + остаток) и первым шагом перед парой V2 (выход — исполнителю);
//   S3) защита: токен не скважины — откат InvalidTokens, владелец при своих; токен с налогом на входе — откат
//       InvalidReserves (Well.sol L711-L718: резерв больше баланса); исполнитель v4 (out/v4) — «kind».
// Кто вызывает: contracts/evmtest/v5steps.mjs (из run.mjs).
// От чего зависит: lib.mjs, world.mjs, vendor/basin, fixtures/TaxToken.sol.
// Настройки: нет.

import { join } from 'node:path';
import { Interface, solidityPacked } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { check, must, view } = L;
const { E18, OWNER, LP, ERC20, world, v2Step, exe, bal, FAR } = W;
const BASIN = 29;
const base = join(L.here, 'vendor', 'basin');
const remap = [['oz/', 'lib/openzeppelin-contracts/contracts/'], ['ozu/', 'lib/openzeppelin-contracts-upgradeable/contracts/']];
const opt = { optimizer: { enabled: true, runs: 200 }, evmVersion: 'cancun' };
const WELL = L.compile(L.solc08, base, 'src/Well.sol', 'Well', opt, remap);
const AQ = L.compile(L.solc08, base, 'src/Aquifer.sol', 'Aquifer', opt, remap);
const CP2 = L.compile(L.solc08, base, 'src/functions/ConstantProduct2.sol', 'ConstantProduct2', opt, remap);
const TAX = L.compile(L.solc08, join(L.here, 'fixtures'), 'TaxToken.sol', 'TaxToken', W.opt);
const I = new Interface(WELL.abi);
const step = (well, tin, tout, bps = 10000) => [BASIN, well, tin, tout, bps, '0x'];
const err = (r) => { try { return I.parseError(r.ret)?.name ?? null; } catch { return null; } };

/// Скважина a/b через Aquifer.boreWell (данные — как LibWellConstructor) с ликвидностью amt каждого токена от LP.
async function wellOf(c, aq, impl, fn, a, b, amt, abiA = ERC20.abi) {
  // abi.encodePacked дополняет элементы массива токенов до 32 байт (Well.sol L79-L104: токены с LOC_VARIABLE по ONE_WORD).
  const imm = solidityPacked(['address', 'uint256', 'address', 'uint256', 'uint256', 'uint256', 'uint256'], [aq, 2, fn, 0, 0, a, b]);
  const init = I.encodeFunctionData('init', ['W', 'W']);
  const r = await must(c, LP, aq, AQ.abi, 'boreWell', [impl, imm, init, '0x' + '00'.repeat(32)]);
  const well = new Interface(AQ.abi).decodeFunctionResult('boreWell', r.ret)[0];
  await must(c, LP, a, abiA, 'approve', [well, 10n ** 30n]);
  await must(c, LP, b, ERC20.abi, 'approve', [well, 10n ** 30n]);
  await must(c, LP, well, WELL.abi, 'addLiquidity', [[amt, amt], 0n, LP, FAR]);
  return well;
}

/// Мир: world.mjs (исполнитель art, цепь opts) + Aquifer, реализация Well, ConstantProduct2, скважина USDT/COIN.
async function env(art, opts) {
  const w = await world(art, opts);
  const { c, usdt, coin, ex } = w;
  const aq = await L.deploy(c, LP, AQ);
  const impl = await L.deploy(c, LP, WELL);
  const fn = await L.deploy(c, LP, CP2);
  const well = await wellOf(c, aq, impl, fn, usdt, coin, 10_000n * E18);
  for (const t of [usdt, coin]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  await must(c, LP, coin, ERC20.abi, 'transfer', [OWNER, 10_000n * E18]);
  return { ...w, aq, impl, fn, well };
}

const swaps = (r, well) => r.logs.filter((l) => l.address.toLowerCase() === well.toLowerCase() && l.topics[0] === I.getEvent('Swap').topicHash)
  .map((l) => I.decodeEventLog('Swap', l.data, l.topics));

/// Сценарии S1–S3. Возвращает запись (шаги S1 на коде out/). Провал — check бросает.
export async function basin() {
  const record = { note: 'EVM ethereumjs Cancun, contracts/out v5, официальный Basin Well (BeanstalkFarms/Basin@ecf69233) — contracts/evmtest/basin.mjs', cases: [] };
  console.log(`официальный Basin: Well ${WELL.runtime.length / 2} байт, Aquifer ${AQ.runtime.length / 2}, ConstantProduct2 ${CP2.runtime.length / 2}`);
  for (const [art, opts, name] of [[W.out, { strict: true }, 'out/'], [W.v2, {}, 'с текстами']]) {
    const e = await env(art, opts);
    const { c, ex, usdt, coin, well } = e;
    const amt = 100n * E18;
    for (const [tin, tout, dir] of [[usdt, coin, 'USDT → COIN'], [coin, usdt, 'COIN → USDT']]) {
      const q = BigInt(await view(c, well, WELL.abi, 'getSwapOut', [tin, tout, amt]));
      const s = step(well, tin, tout);
      const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [s]));
      check(!bad.ok && (art === W.out ? bad.ret === '0x' : bad.reason === 'minOut'), `BASIN ${dir} (${name}): minOut = getSwapOut + 1 — откат`);
      const ib = await bal(c, tin, OWNER);
      const ob = await bal(c, tout, OWNER);
      const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [s]));
      check(r.ok, `BASIN ${dir} (${name}): обмен прошёл (газ ${r.gas})`);
      const got = (await bal(c, tout, OWNER)) - ob;
      const ev = swaps(r, well);
      check(q > 0n && got === q && ev.length === 1 && BigInt(ev[0].amountOut) === q && ev[0].recipient.toLowerCase() === OWNER.toLowerCase(),
        `BASIN ${dir} (${name}): владелец получил ровно getSwapOut = amountOut события Swap скважины (${got}), получатель — владелец`);
      check(ib - (await bal(c, tin, OWNER)) === amt && BigInt(ev[0].amountIn) === amt, `BASIN ${dir} (${name}): списано ровно amountIn`);
      check((await bal(c, tin, ex)) === 0n && (await bal(c, tout, ex)) === 0n && BigInt(await view(c, tin, ERC20.abi, 'allowance', [ex, well])) === 0n,
        `BASIN ${dir} (${name}): на исполнителе пусто, разрешение скважине 0`);
      if (art === W.out) record.cases.push({ kind: BASIN, well, token_in: tin, token_out: tout, amount_in: amt.toString(), got: got.toString(), gas: r.gas.toString() });
    }
  }
  {
    const e = await env(W.v2, {});
    const { c, ex, usdt, coin, w, pairCW, well } = e;
    const ub = await bal(c, usdt, OWNER);
    const amt = 20n * E18;
    const two = await L.call(c, OWNER, ex, exe(usdt, amt, coin, 1n, [step(well, usdt, coin, 5000), step(well, usdt, coin)]));
    const ev = swaps(two, well);
    check(two.ok && ev.length === 2 && BigInt(ev[0].amountIn) === amt / 2n && BigInt(ev[1].amountIn) === amt / 2n
      && ub - (await bal(c, usdt, OWNER)) === amt && (await bal(c, usdt, ex)) === 0n && (await bal(c, coin, ex)) === 0n,
      'BASIN двумя долями (50 % + остаток): второй шаг берёт вход с баланса исполнителя, на исполнителе пусто');
    const wb = await bal(c, w, OWNER);
    const r = await L.call(c, OWNER, ex, exe(usdt, 100n * E18, w, 1n, [step(well, usdt, coin), v2Step(pairCW, coin, w)]));
    const mid = swaps(r, well);
    check(r.ok && mid.length === 1 && mid[0].recipient.toLowerCase() === ex.toLowerCase() && (await bal(c, w, OWNER)) > wb
      && (await bal(c, coin, ex)) === 0n, 'BASIN первым шагом: выход — исполнителю (следующий шаг), затем пара V2 → WBNB владельцу');
  }
  {
    const e = await env(W.v2, {});
    const { c, ex, usdt, coin, w, aq, impl, fn, well } = e;
    await must(c, OWNER, w, W.WETH.abi, 'deposit', [], E18);
    await must(c, OWNER, w, W.WETH.abi, 'approve', [ex, 10n ** 30n]);
    const wb = await bal(c, w, OWNER);
    const nt = await L.call(c, OWNER, ex, exe(w, E18, coin, 0n, [step(well, w, coin)]));
    check(!nt.ok && err(nt) === 'InvalidTokens' && (await bal(c, w, OWNER)) === wb, `BASIN: токен не скважины (WBNB) — откат ${err(nt)}, владелец при своих`);
    const tax = await L.deploy(c, LP, TAX, ['uint256'], [10n ** 30n]);
    await must(c, LP, tax, TAX.abi, 'transfer', [OWNER, 1_000n * E18]);
    const tw = await wellOf(c, aq, impl, fn, tax, coin, 10_000n * E18, TAX.abi);
    await must(c, OWNER, tax, TAX.abi, 'approve', [ex, 10n ** 30n]);
    const tb = BigInt(await view(c, tax, TAX.abi, 'balanceOf', [OWNER]));
    const tr = await L.call(c, OWNER, ex, exe(tax, 10n * E18, coin, 0n, [step(tw, tax, coin)]));
    check(!tr.ok && err(tr) === 'InvalidReserves' && BigInt(await view(c, tax, TAX.abi, 'balanceOf', [OWNER])) === tb,
      `BASIN: токен с налогом на входе — откат ${err(tr)}, владелец при своих`);
    check((await view(c, usdt, ERC20.abi, 'balanceOf', [ex])) === 0n, 'BASIN защита: на исполнителе пусто');
  }
  {
    const e = await env(W.v4f, {});
    const r = await L.call(e.c, OWNER, e.ex, exe(e.usdt, E18, e.coin, 0n, [step(e.well, e.usdt, e.coin)]));
    check(!r.ok && r.reason === 'kind', 'исполнитель v4 (out/v4): шаг BASIN (29) — откат «kind»');
  }
  return record;
}
