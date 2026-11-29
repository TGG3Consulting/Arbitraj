// Файл: contracts/evmtest/shell.mjs
// Что делает: T488-03 — шаг SHELL (31) исполнителя ArbExecutor v5 с ОФИЦИАЛЬНЫМ кодом Shell Protocol v2:
//   Shell-Protocol/Shell-Protocol@bfbba01 («Proteus Launch»; src/ocean/* без отличий от aaa0ccf — Old Ocean, решение 486):
//   src/ocean/Ocean.sol, src/proteus/{LiquidityPoolProxy, Proteus}.sol, src/mocks/ERC20MintsToDeployer.sol (монета 6 знаков)
//   и их импорты; @openzeppelin/contracts 4.7.3 (нижняя граница ^4.7.3 package.json — lock-файла в репозитории нет),
//   abdk-libraries-solidity 3.0.0 (^3.0.0) — vendor/shell (lib/ — каталог node_modules), хеши — vendor/SHA256SUMS.
//   Сборка — solc 0.8.10 (foundry.toml, pragma =0.8.10), optimizer runs 10 000 000 (hardhat.config.js); код больше
//   EIP-170 — цепь теста без предела (lib.mjs chain; предел кода out/ — run.mjs, п. 1). Пул — как test/ProteusIntegration.js
//   репозитория: Ocean("") → LiquidityPoolProxy(idX, idY, Ocean, начальный выпуск LP) → Proteus(ms, as, bs, ks — числа того
//   же теста) → setImplementation → две первые ликвидности computeOutputAmount (токен → LP). Котировка —
//   LiquidityPoolProxy.swapGivenInputAmount (18 знаков учёта Ocean; комиссия развёртки Ocean по умолчанию 0 —
//   unwrapFeeDivisor = max, Ocean.sol L194; усечение знаков при развёртке уходит Ocean, L1051-L1058).
//   H1) обе стороны на коде contracts/out/ и на сборке с текстами: USDT (18) ↔ USD6 (6 знаков, data decIn), ETH → COIN
//       (native 1: обёртка.withdraw → doMultipleInteractions{value}), COIN → ETH (native 2: unwrapEther → обёртка.deposit):
//       владелец получил ровно котировку пула (в знаках монеты выхода) = outputAmount события ComputeOutputAmount Ocean
//       (пользователь — исполнитель), списано ровно amountIn, на исполнителе нет ни монет, ни ETH, ни ERC-1155 учёта Ocean,
//       разрешение Ocean 0; minOut + 1 — откат;
//   H2) двумя долями и первым шагом перед парой V2;
//   H3) защита: «пул» шага — не primitive с этими токенами (чужой пул) — откат, владелец при своих; decIn > 18 — откат
//       (у сборки с текстами — «shell»); исполнитель v4 (out/v4) — «kind».
// Кто вызывает: contracts/evmtest/v5steps.mjs (из run.mjs).
// От чего зависит: lib.mjs, world.mjs, vendor/shell.
// Настройки: нет.

import { join } from 'node:path';
import { Interface, solidityPackedKeccak256 } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { check, must, view, coder } = L;
const { E18, OWNER, LP, ERC20, world, v2Step, exe, bal } = W;
const SHELL = 31;
const base = join(L.here, 'vendor', 'shell');
const remap = [['@openzeppelin/', 'lib/@openzeppelin/'], ['abdk-libraries-solidity/', 'lib/abdk-libraries-solidity/']];
const opt = { optimizer: { enabled: true, runs: 10_000_000 } };
const OCEAN = L.compile(L.solc0810, base, 'src/ocean/Ocean.sol', 'Ocean', opt, remap);
const PROXY = L.compile(L.solc0810, base, 'src/proteus/LiquidityPoolProxy.sol', 'LiquidityPoolProxy', opt, remap);
const PROTEUS = L.compile(L.solc0810, base, 'src/proteus/Proteus.sol', 'Proteus', opt, remap);
const MINT = L.compile(L.solc0810, base, 'src/mocks/ERC20MintsToDeployer.sol', 'ERC20MintsToDeployer', opt, remap);
const OI = new Interface(OCEAN.abi);
const ETHER = '0x0000000000000000000000000000004574686572';
const id = (t) => BigInt(solidityPackedKeccak256(['address', 'uint256'], [t, 0]));
const ia = (t, a) => '0x' + ((BigInt(t) << 248n) | BigInt(a)).toString(16).padStart(64, '0');
const ZERO32 = '0x' + '00'.repeat(32);
// test/ProteusIntegration.js (bfbba01): ms, as, bs, ks в 1e18 → ABDK 64.64 (× 2^64 / 1e18).
const Q = (x) => (BigInt(x) * 2n ** 64n) / E18;
const MS = ['25640378140000000', '52631955610000000', '176486037900000000', '333371587500000000', '538520049000000000', '818226110700000000', '1222303769000000000', '1857512075000000000', '3000976136000000000', '5669257622000000000', '19011780730000000000', '39026042580000000000'].map(Q);
const AS = ['-37864635818100000000', '994494574800000000', '996568165800000000', '998949728700000000', '999003351700000000', '999065034500000000', '998979292200000000', '999069324400000000', '999115634600000000', '998897196900000000', '998645883200000000', '998580698800000000', '0'].map(Q);
const BS = ['0', '999132540000000000', '999241988500000000', '999663642100000000', '999681583100000000', '999714939200000000', '999644436200000000', '999755147900000000', '999841839000000000', '999179148000000000', '997728241700000000', '996418148900000000', '-37974234723700000000'].map(Q);
const KS = [2n ** 64n, ...['6254859434000000000000', '9513601567000000000000', '28746117460000000000000', '30310444480000000000000', '32671558110000000000000', '28962612650000000000000', '33907851000000000000000', '38232547770000000000000', '20723726300000000000000', '10996470220000000000000', '7973373974000000000000', '997878522800000000'].map(Q)];
const step = (ocean, prim, tin, tout, nat, dec, bps = 10000) => [SHELL, ocean, tin, tout, bps, coder.encode(['address', 'uint8', 'uint8'], [prim, nat, dec])];

/// Пул Proteus монет x / y (адрес ETHER — нативная учёта) с ликвидностью amt (18 знаков учёта) каждой от LP. Возвращает адрес прокси.
async function poolOf(c, ocean, impl, x, y, amt) {
  const proxy = await L.deploy(c, LP, PROXY, ['uint256', 'uint256', 'address', 'uint256'], [id(x), id(y), ocean, 200n * E18]);
  await must(c, LP, proxy, PROXY.abi, 'setImplementation', [impl]);
  const lp = BigInt(await view(c, proxy, PROXY.abi, 'lpTokenId'));
  const it = [];
  let value = 0n;
  for (const t of [x, y]) {
    if (t === ETHER) value = amt;
    else { await must(c, LP, t, ERC20.abi, 'approve', [ocean, 10n ** 30n]); it.push([ia(0, t), 0n, 0n, amt, ZERO32]); }
  }
  for (const t of [x, y]) it.push([ia(7, proxy), id(t), lp, amt, ZERO32]);
  await must(c, LP, ocean, OCEAN.abi, 'doMultipleInteractions', [it, [id(x), id(y), lp]], value);
  return proxy;
}

/// Мир: world.mjs (исполнитель art) + Ocean, Proteus, монета USD6 (6 знаков), пулы USDT/USD6 и ETH/COIN по 10 000.
async function env(art) {
  const e = await world(art);
  const { c, usdt, coin, w, ex } = e;
  const ocean = await L.deploy(c, LP, OCEAN, ['string'], ['']);
  const impl = await L.deploy(c, LP, PROTEUS, ['int128[]', 'int128[]', 'int128[]', 'int128[]'], [MS, AS, BS, KS]);
  const usd6 = await L.deploy(c, LP, MINT, ['uint256', 'uint8'], [10n ** 18n, 6]);
  const amt = 10_000n * E18;
  const stable = await poolOf(c, ocean, impl, usdt, usd6, amt);
  const eth = await poolOf(c, ocean, impl, ETHER, coin, amt);
  await must(c, LP, usd6, ERC20.abi, 'transfer', [OWNER, 10_000n * 10n ** 6n]);
  await must(c, LP, coin, ERC20.abi, 'transfer', [OWNER, 1_000n * E18]);
  await must(c, OWNER, w, W.WETH.abi, 'deposit', [], 1_000n * E18);
  for (const t of [usdt, usd6, coin, w]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  return { ...e, ocean, impl, usd6, stable, eth };
}

/// События ComputeOutputAmount Ocean в итоге вызова.
const computed = (r, ocean) => r.logs.filter((l) => l.address.toLowerCase() === ocean.toLowerCase() && l.topics[0] === OI.getEvent('ComputeOutputAmount').topicHash)
  .map((l) => OI.decodeEventLog('ComputeOutputAmount', l.data, l.topics));
/// Пусто ли у исполнителя: монеты, ETH и ERC-1155 учёта Ocean по всем id.
async function empty(e, tokens) {
  const { c, ex, ocean } = e;
  for (const t of tokens) if ((await bal(c, t, ex)) !== 0n) return false;
  for (const t of [...tokens, ETHER]) if (BigInt(await view(c, ocean, OCEAN.abi, 'balanceOf', [ex, id(t)])) !== 0n) return false;
  return (await L.balance(c, ex)) === 0n;
}

/// Сценарии H1–H3. Возвращает запись (шаги H1 на коде out/). Провал — check бросает.
export async function shell() {
  const record = { note: 'EVM ethereumjs Cancun, contracts/out v5, официальный Shell v2 Ocean + Proteus (Shell-Protocol/Shell-Protocol@bfbba01) — contracts/evmtest/shell.mjs', cases: [] };
  console.log(`официальный Shell v2: Ocean ${OCEAN.runtime.length / 2} байт, LiquidityPoolProxy ${PROXY.runtime.length / 2}, Proteus ${PROTEUS.runtime.length / 2}`);
  for (const [art, name] of [[W.out, 'out/'], [W.v2, 'с текстами']]) {
    const e = await env(art);
    const { c, ex, ocean, usdt, usd6, coin, w, stable, eth } = e;
    const cases = [
      [stable, usdt, usd6, usdt, usd6, 0, 18, 100n * E18, 'USDT → USD6'],
      [stable, usd6, usdt, usd6, usdt, 0, 6, 100n * 10n ** 6n, 'USD6 → USDT'],
      [eth, w, coin, ETHER, coin, 1, 18, 10n * E18, 'ETH → COIN'],
      [eth, coin, w, coin, ETHER, 2, 18, 10n * E18, 'COIN → ETH'],
    ];
    for (const [pool, tin, tout, xin, xout, nat, dec, amt, dir] of cases) {
      const q18 = BigInt(await view(c, pool, PROXY.abi, 'swapGivenInputAmount', [id(xin), amt * 10n ** BigInt(18 - dec)]));
      const outDec = tout === usd6 ? 6 : 18;
      const q = q18 / 10n ** BigInt(18 - outDec);
      const s = step(ocean, pool, tin, tout, nat, dec);
      const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [s]));
      check(!bad.ok && (art === W.out ? bad.ret === '0x' : bad.reason === 'minOut'), `SHELL ${dir} (${name}): minOut = котировка + 1 — откат`);
      const ib = await bal(c, tin, OWNER);
      const ob = await bal(c, tout, OWNER);
      const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [s]));
      check(r.ok, `SHELL ${dir} (${name}): обмен прошёл (газ ${r.gas})`);
      const got = (await bal(c, tout, OWNER)) - ob;
      const ev = computed(r, ocean);
      check(q > 0n && got === q && ev.length === 1 && BigInt(ev[0].outputAmount) === q18 && ev[0].user.toLowerCase() === ex.toLowerCase()
        && BigInt(ev[0].inputToken) === id(xin) && BigInt(ev[0].outputToken) === id(xout),
        `SHELL ${dir} (${name}): владелец получил ровно котировку пула (${got}) = outputAmount ComputeOutputAmount Ocean (${q18} в 18 знаках)`);
      check(ib - (await bal(c, tin, OWNER)) === amt, `SHELL ${dir} (${name}): списано ровно amountIn`);
      check((await empty(e, [usdt, usd6, coin, w])) && BigInt(await view(c, tin, ERC20.abi, 'allowance', [ex, ocean])) === 0n,
        `SHELL ${dir} (${name}): на исполнителе нет ни монет, ни ETH, ни ERC-1155 Ocean; разрешение Ocean 0`);
      if (art === W.out) record.cases.push({ kind: SHELL, ocean, primitive: pool, token_in: tin, token_out: tout, data: s[5], amount_in: amt.toString(), got: got.toString(), gas: r.gas.toString() });
    }
  }
  {
    const e = await env(W.v2);
    const { c, ex, ocean, usdt, usd6, coin, w, stable, pairCU } = e;
    const ub = await bal(c, usdt, OWNER);
    const amt = 20n * E18;
    const two = await L.call(c, OWNER, ex, exe(usdt, amt, usd6, 1n, [step(ocean, stable, usdt, usd6, 0, 18, 5000), step(ocean, stable, usdt, usd6, 0, 18)]));
    const ev = computed(two, ocean);
    check(two.ok && ev.length === 2 && BigInt(ev[0].inputAmount) === amt / 2n && ub - (await bal(c, usdt, OWNER)) === amt
      && (await empty(e, [usdt, usd6, coin, w])), 'SHELL двумя долями (50 % + остаток): второй шаг берёт вход с баланса исполнителя, на исполнителе пусто');
    const cb = await bal(c, coin, OWNER);
    const r = await L.call(c, OWNER, ex, exe(w, E18, usdt, 1n, [step(ocean, e.eth, w, coin, 1, 18), v2Step(pairCU, coin, usdt)]));
    check(r.ok && computed(r, ocean).length === 1 && (await bal(c, coin, OWNER)) === cb && (await empty(e, [usdt, usd6, coin, w])),
      'SHELL первым шагом (ETH → COIN): выход COIN — исполнителю (следующий шаг), затем пара V2 → USDT владельцу');
  }
  {
    const e = await env(W.v2);
    const { c, ex, ocean, usdt, coin, eth } = e;
    const ub = await bal(c, usdt, OWNER);
    const fo = await L.call(c, OWNER, ex, exe(usdt, E18, coin, 0n, [step(ocean, eth, usdt, coin, 0, 18)]));
    check(!fo.ok && (await bal(c, usdt, OWNER)) === ub, 'SHELL: пул шага без этих токенов (ETH/COIN для USDT) — откат, владелец при своих');
    const d19 = await L.call(c, OWNER, ex, exe(usdt, E18, coin, 0n, [step(ocean, eth, usdt, coin, 0, 19)]));
    check(!d19.ok && d19.reason === 'shell', 'SHELL: decIn = 19 — откат «shell»');
  }
  {
    const e = await env(W.v4f);
    const r = await L.call(e.c, OWNER, e.ex, exe(e.usdt, E18, e.usd6, 0n, [step(e.ocean, e.stable, e.usdt, e.usd6, 0, 18)]));
    check(!r.ok && r.reason === 'kind', 'исполнитель v4 (out/v4): шаг SHELL (31) — откат «kind»');
  }
  return record;
}
