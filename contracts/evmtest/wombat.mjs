// Файл: contracts/evmtest/wombat.mjs
// Что делает: T488-03 — шаг WOMBAT (30) исполнителя ArbExecutor v5 с ОФИЦИАЛЬНЫМ кодом Wombat Exchange:
//   wombat-exchange/v1-core@2ac067b8 (contracts/wombat-core/pool/HighCovRatioFeePoolV2.sol → PoolV2.sol, CoreV2.sol,
//   PausableAssets.sol; asset/Asset.sol и их импорты) и OpenZeppelin из yarn.lock коммита — @openzeppelin/contracts 4.2.0,
//   @openzeppelin/contracts-upgradeable 4.5.0 (npm, файлы без изменений) — vendor/wombat (lib/@openzeppelin — каталог
//   node_modules репозитория), хеши — vendor/SHA256SUMS. Лицензия Wombat — BUSL-1.1 (vendor/wombat/LICENSE): код только
//   для этого теста, в сети не разворачивается. Сборка — solc 0.8.5 и optimizer runs 10000 (hardhat.config.ts коммита).
//   Собранный так пул — 26 086 байт > EIP-170 (развёрнутые реализации — solc 0.8.18 с путём обмена без отличий от
//   2ac067b8, docs/sources/wombat_arbitrum/README.md; их настроек сборки в репозитории нет), поэтому цепь этого теста —
//   без предела размера кода (lib.mjs chain); предел у кода out/ проверяет run.mjs (п. 1).
//   Пул — реализация HighCovRatioFeePoolV2 без прокси (в сети — за прокси, логика та же): initialize(amp, haircut),
//   Asset(токен) + setPool + addAsset, ликвидность — PoolV2.deposit. Параметры amp 0,002 и haircut 0,01 % — для теста
//   (не числа развёрнутого пула). Котировка — PoolV2.quotePotentialSwap.
//   M1) обе стороны на коде contracts/out/ и на сборке с текстами: владелец получил ровно quotePotentialSwap = toAmount
//       события Swap пула, списано ровно amountIn (переводом исполнитель → актив входа), выход — переводом актив выхода →
//       владелец, на исполнителе пусто, разрешение пулу 0; minOut + 1 — откат;
//   M2) двумя долями и первым шагом перед парой V2;
//   M3) защита: пул на паузе — откат «Pausable: paused»; актив входа на паузе — WOMBAT_ASSET_ALREADY_PAUSED; токен без
//       актива — WOMBAT_ASSET_NOT_EXISTS; владелец при своих; исполнитель v4 (out/v4) — «kind».
// Кто вызывает: contracts/evmtest/v5steps.mjs (из run.mjs).
// От чего зависит: lib.mjs, world.mjs, vendor/wombat.
// Настройки: нет.

import { join } from 'node:path';
import { Interface } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { check, must, view } = L;
const { E18, OWNER, LP, ERC20, world, v2Step, exe, bal, FAR } = W;
const WOMBAT = 30;
const base = join(L.here, 'vendor', 'wombat');
const remap = [['@openzeppelin/', 'lib/@openzeppelin/']];
const opt = { optimizer: { enabled: true, runs: 10000 } };
const POOL = L.compile(L.solc085, base, 'contracts/wombat-core/pool/HighCovRatioFeePoolV2.sol', 'HighCovRatioFeePoolV2', opt, remap);
const ASSET = L.compile(L.solc085, base, 'contracts/wombat-core/asset/Asset.sol', 'Asset', opt, remap);
const I = new Interface(POOL.abi);
const step = (pool, tin, tout, bps = 10000) => [WOMBAT, pool, tin, tout, bps, '0x'];
const err = (r) => { try { const e = I.parseError(r.ret); return e?.name === 'Error' ? e.args[0] : e?.name ?? r.reason; } catch { return r.reason; } };

/// Мир: world.mjs (исполнитель art, цепь opts) + пул Wombat с активами USDT и COIN (по 10 000 от LP).
async function env(art, opts) {
  const w = await world(art, opts);
  const { c, usdt, coin, ex } = w;
  const pool = await L.deploy(c, LP, POOL);
  await must(c, LP, pool, POOL.abi, 'initialize', [2n * 10n ** 15n, 10n ** 14n]);
  for (const t of [usdt, coin]) {
    const a = await L.deploy(c, LP, ASSET, ['address', 'string', 'string'], [t, 'A', 'A']);
    await must(c, LP, a, ASSET.abi, 'setPool', [pool]);
    await must(c, LP, pool, POOL.abi, 'addAsset', [t, a]);
    await must(c, LP, t, ERC20.abi, 'approve', [pool, 10n ** 30n]);
    await must(c, LP, pool, POOL.abi, 'deposit', [t, 10_000n * E18, 0n, LP, FAR, false]);
    await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  }
  await must(c, LP, coin, ERC20.abi, 'transfer', [OWNER, 10_000n * E18]);
  const asset = async (t) => view(c, pool, POOL.abi, 'addressOfAsset', [t]);
  return { ...w, pool, asset };
}

const swaps = (r, pool) => r.logs.filter((l) => l.address.toLowerCase() === pool.toLowerCase() && l.topics[0] === I.getEvent('Swap').topicHash)
  .map((l) => I.decodeEventLog('Swap', l.data, l.topics));
const transfers = (r, t, from, to) => {
  const T = new Interface(ERC20.abi).getEvent('Transfer').topicHash;
  return r.logs.filter((l) => l.address.toLowerCase() === t.toLowerCase() && l.topics[0] === T
    && BigInt(l.topics[1]) === BigInt(from) && BigInt(l.topics[2]) === BigInt(to));
};

/// Сценарии M1–M3. Возвращает запись (шаги M1 на коде out/). Провал — check бросает.
export async function wombat() {
  const record = { note: 'EVM ethereumjs Cancun, contracts/out v5, официальный Wombat PoolV2 (wombat-exchange/v1-core@2ac067b8) — contracts/evmtest/wombat.mjs', cases: [] };
  console.log(`официальный Wombat: HighCovRatioFeePoolV2 ${POOL.runtime.length / 2} байт, Asset ${ASSET.runtime.length / 2}`);
  for (const [art, opts, name] of [[W.out, {}, 'out/'], [W.v2, {}, 'с текстами']]) {
    const e = await env(art, opts);
    const { c, ex, usdt, coin, pool } = e;
    const amt = 100n * E18;
    for (const [tin, tout, dir] of [[usdt, coin, 'USDT → COIN'], [coin, usdt, 'COIN → USDT']]) {
      const q = BigInt((await view(c, pool, POOL.abi, 'quotePotentialSwap', [tin, tout, amt])));
      const s = step(pool, tin, tout);
      const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [s]));
      check(!bad.ok && (art === W.out ? bad.ret === '0x' : bad.reason === 'minOut'), `WOMBAT ${dir} (${name}): minOut = quotePotentialSwap + 1 — откат`);
      const ib = await bal(c, tin, OWNER);
      const ob = await bal(c, tout, OWNER);
      const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [s]));
      check(r.ok, `WOMBAT ${dir} (${name}): обмен прошёл (газ ${r.gas})`);
      const got = (await bal(c, tout, OWNER)) - ob;
      const ev = swaps(r, pool);
      check(q > 0n && got === q && ev.length === 1 && BigInt(ev[0].toAmount) === q && ev[0].to.toLowerCase() === OWNER.toLowerCase(),
        `WOMBAT ${dir} (${name}): владелец получил ровно quotePotentialSwap = toAmount события Swap (${got})`);
      check(ib - (await bal(c, tin, OWNER)) === amt && transfers(r, tin, ex, await e.asset(tin)).length === 1
        && transfers(r, tout, await e.asset(tout), OWNER).length === 1,
        `WOMBAT ${dir} (${name}): списано ровно amountIn (исполнитель → актив входа), выход — актив выхода → владелец`);
      check((await bal(c, tin, ex)) === 0n && (await bal(c, tout, ex)) === 0n && BigInt(await view(c, tin, ERC20.abi, 'allowance', [ex, pool])) === 0n,
        `WOMBAT ${dir} (${name}): на исполнителе пусто, разрешение пулу 0`);
      if (art === W.out) record.cases.push({ kind: WOMBAT, pool, token_in: tin, token_out: tout, amount_in: amt.toString(), got: got.toString(), gas: r.gas.toString() });
    }
  }
  {
    const e = await env(W.v2, {});
    const { c, ex, usdt, coin, w, pairCW, pool } = e;
    const ub = await bal(c, usdt, OWNER);
    const amt = 20n * E18;
    const two = await L.call(c, OWNER, ex, exe(usdt, amt, coin, 1n, [step(pool, usdt, coin, 5000), step(pool, usdt, coin)]));
    const ev = swaps(two, pool);
    check(two.ok && ev.length === 2 && BigInt(ev[0].fromAmount) === amt / 2n && BigInt(ev[1].fromAmount) === amt / 2n
      && ub - (await bal(c, usdt, OWNER)) === amt && (await bal(c, usdt, ex)) === 0n && (await bal(c, coin, ex)) === 0n,
      'WOMBAT двумя долями (50 % + остаток): второй шаг берёт вход с баланса исполнителя, на исполнителе пусто');
    const wb = await bal(c, w, OWNER);
    const r = await L.call(c, OWNER, ex, exe(usdt, 100n * E18, w, 1n, [step(pool, usdt, coin), v2Step(pairCW, coin, w)]));
    const mid = swaps(r, pool);
    check(r.ok && mid.length === 1 && mid[0].to.toLowerCase() === ex.toLowerCase() && (await bal(c, w, OWNER)) > wb && (await bal(c, coin, ex)) === 0n,
      'WOMBAT первым шагом: выход — исполнителю (следующий шаг), затем пара V2 → WBNB владельцу');
  }
  {
    const e = await env(W.v2, {});
    const { c, ex, usdt, coin, w, pool } = e;
    const ub = await bal(c, usdt, OWNER);
    await must(c, LP, pool, POOL.abi, 'pauseAsset', [usdt]);
    const pa = await L.call(c, OWNER, ex, exe(usdt, E18, coin, 0n, [step(pool, usdt, coin)]));
    check(!pa.ok && err(pa) === 'WOMBAT_ASSET_ALREADY_PAUSED' && (await bal(c, usdt, OWNER)) === ub, `WOMBAT: актив входа на паузе — откат ${err(pa)}, владелец при своих`);
    await must(c, LP, pool, POOL.abi, 'unpauseAsset', [usdt]);
    await must(c, LP, pool, POOL.abi, 'pause', []);
    const pp = await L.call(c, OWNER, ex, exe(usdt, E18, coin, 0n, [step(pool, usdt, coin)]));
    check(!pp.ok && err(pp) === 'Pausable: paused' && (await bal(c, usdt, OWNER)) === ub, `WOMBAT: пул на паузе — откат «${err(pp)}», владелец при своих`);
    await must(c, LP, pool, POOL.abi, 'unpause', []);
    await must(c, OWNER, w, W.WETH.abi, 'deposit', [], E18);
    await must(c, OWNER, w, W.WETH.abi, 'approve', [ex, 10n ** 30n]);
    const nt = await L.call(c, OWNER, ex, exe(w, E18, coin, 0n, [step(pool, w, coin)]));
    check(!nt.ok && err(nt) === 'WOMBAT_ASSET_NOT_EXISTS' && (await bal(c, w, OWNER)) === E18, `WOMBAT: токен без актива (WBNB) — откат ${err(nt)}`);
  }
  {
    const e = await env(W.v4f, {});
    const r = await L.call(e.c, OWNER, e.ex, exe(e.usdt, E18, e.coin, 0n, [step(e.pool, e.usdt, e.coin)]));
    check(!r.ok && r.reason === 'kind', 'исполнитель v4 (out/v4): шаг WOMBAT (30) — откат «kind»');
  }
  return record;
}
