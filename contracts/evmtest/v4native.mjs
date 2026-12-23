// Файл: contracts/evmtest/v4native.mjs
// Что делает: решение 584 (Б) — EVM-тест исполнителя v7 (фронт ArbExecutorV7 + движок v6 + модуль ArbExecutorV7Native) на
//   ОФИЦИАЛЬНОМ PoolManager Uniswap V4 и НАСТОЯЩЕМ коде WETH9 Ethereum (v4native_env.mjs):
//   N0) out/v7 = сборка с настройками build-v7.mjs (фронт, движок, модуль; bin и bin-runtime); движок v7 = движок v6 побайтно
//       (out/v6/); EIP-170 каждого кода; адреса движка и модуля = фронт.create(1) / create(2), слоты engine / native4;
//   N1) на коде в сети (strip, цепь с пределом EIP-170) и на сборке с текстами откатов — шаг UNI_V4 нативного пула:
//       покупка ETH (USDT → WETH, выход в нативной: take → deposit), продажа ETH (WETH → USDT: WETH9.withdraw шлёт ETH
//       фронту стипендией 2300 газа → fallback → receive движка), получено = выход события Swap менеджера, списано = вход,
//       minOut + 1 — откат, на фронте / движке / модуле ETH, WETH, USDT, COIN = 0;
//   N2) круг USDT → ETH → COIN → USDT: два нативных шага подряд (выход ETH → вход ETH) и ERC-20 шаг UNI_V4 — одна доля;
//   N3) ERC-20 пул UNI_V4 на v7 идёт движком (модуль откатил бы «native»): получено = событие Swap;
//   N4) executeWithTip с нативным шагом (продажа ETH): получатель +чаевые, обмен прошёл;
//   те же N1–N4 на коде PoolManager из сети Ethereum и I1–I3 на кодах Vault / CL / Bin из сети BSC (критик 584 В2);
//   затем сценарии защиты (v4native_cases.mjs), дополнение И — Infinity CL / Bin с нативным BNB (v4native_inf.mjs) и займ
//   FlashCycle с v7 (v4native_flash.mjs).
//   Последняя строка «ВСЕ ПРОВЕРКИ ПРОШЛИ» — успех; ошибка — «НЕ ПРОШЛО: …» и код выхода ≠ 0.
// Кто вызывает: CI — .github/workflows/v7-executor.yml (после node contracts/build-v7.mjs).
// От чего зависит: lib.mjs, world.mjs, v4native_env.mjs, v4native_cases.mjs, v4native_inf.mjs, v4native_flash.mjs,
//   contracts/out/v7/*.
// Настройки: нет.
import { Interface, keccak256 } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as N from './v4native_env.mjs';
import { cases } from './v4native_cases.mjs';
import { flashV7 } from './v4native_flash.mjs';
import { infinity } from './v4native_inf.mjs';

const { check, view } = L;
const { E18, OWNER } = W;
const same = (a, b) => a.toLowerCase() === b.toLowerCase();

/// Один шаг: пробный вызов (выход), minOut + 1 — откат, настоящий вызов; сверка с событием Swap менеджера и пустотой
/// исполнителя. zf — вход в currency0 ключа. Возвращает итог вызова.
async function one(e, art, step, tin, tout, amt, zf, tag) {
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
  const paid = inB - (await W.bal(c, tin, OWNER));
  const ev = N.swaps(r, e.pm);
  check(ev.length === 1, `${tag}: одно событие Swap менеджера`);
  const [a0, a1] = ev[0];
  const [evIn, evOut] = zf ? [-a0, a1] : [-a1, a0];
  check(got === evOut && got > 0n, `${tag}: получено ${got} = выход события Swap`);
  check(paid === amt && evIn === amt, `${tag}: списано ${paid} = вход события Swap = сумма шага`);
  check(await N.empty(e, [ex, e.eng, e.mod]), `${tag}: на фронте, движке и модуле ETH / WETH / USDT / COIN = 0`);
  return r;
}

/// N1–N4 на сборке art. strict — цепь с пределом EIP-170 (код в сети).
async function core(art, strict, label, net = false) {
  const e = await N.env(art, { strict, net });
  const { c, ex, pm, usdt, coin, weth, kU, kC, kUC } = e;
  check(keccak256(N.WETH9_CODE) === N.WETH9_HASH, `${label}: обёртка — код WETH9 Ethereum (keccak = codeHash узла)`);
  check(same(await view(c, ex, art.front.abi, 'engine'), e.eng) && same(await view(c, ex, art.front.abi, 'native4'), e.mod),
    `${label}: engine = фронт.create(1), native4 = фронт.create(2)`);
  check((await N.code(c, e.eng)) === art.engine.runtime && (await N.code(c, e.mod)) === art.module.runtime,
    `${label}: код движка и модуля = сборка`);
  check(same(await view(c, ex, art.front.abi, 'wnative'), weth) && same(await view(c, ex, art.front.abi, 'owner'), OWNER),
    `${label}: owner = кошелёк, wnative = WETH9`);
  await one(e, art, N.uniStep(pm, kU, usdt, weth), usdt, weth, 600n * E18, false, `${label} N1 покупка ETH`);
  const sell = await one(e, art, N.uniStep(pm, kU, weth, usdt), weth, usdt, E18, true, `${label} N1 продажа ETH (WETH9.withdraw → фронт, 2300 газа)`);
  check(sell.ok, `${label}: приём ETH от WETH9 через fallback фронта уложился в стипендию 2300`);
  const [u0] = N.sort(usdt, coin);
  await one(e, art, N.uniStep(pm, kUC, usdt, coin), usdt, coin, 60n * E18, u0 === usdt, `${label} N3 ERC-20 UNI_V4 на v7 — движком`);
  const loop = [N.uniStep(pm, kU, usdt, weth), N.uniStep(pm, kC, weth, coin), N.uniStep(pm, kUC, coin, usdt)];
  const ub = await W.bal(c, usdt, OWNER);
  const r = await L.call(c, OWNER, ex, N.exe(art, usdt, 600n * E18, usdt, 0n, loop));
  check(r.ok && N.swaps(r, pm).length === 3, `${label} N2: круг USDT → ETH → COIN → USDT прошёл (3 обмена, газ ${r.gas})`);
  const back = (await W.bal(c, usdt, OWNER)) - (ub - 600n * E18);
  check(back > 0n && back < 600n * E18, `${label} N2: вернулось ${back} USDT из 600 (комиссии трёх пулов)`);
  check(await N.empty(e, [ex, e.eng, e.mod]), `${label} N2: на исполнителе пусто`);
  const to = '0x' + 'd4'.repeat(20);
  const tip = 10n ** 15n;
  const call = N.exe(art, weth, E18, usdt, 1n, [N.uniStep(pm, kU, weth, usdt)]);
  const t = await L.call(c, OWNER, ex, new Interface(art.front.abi).encodeFunctionData('executeWithTip', [call, to, tip]), tip);
  check(t.ok && (await L.balance(c, to)) === tip, `${label} N4: executeWithTip с нативным шагом — прошёл, получатель +чаевые`);
  check(await N.empty(e, [ex, e.eng, e.mod]), `${label} N4: на исполнителе пусто`);
}

const strip = N.buildV7(true);
const text = N.buildV7(false);
// N0: артефакты out/v7 (их пишет build-v7.mjs перед этим тестом) = сборка; движок = v6.
for (const [name, part] of [['ArbExecutor', strip.front], ['ArbExecutorV6Engine', strip.engine], ['ArbExecutorV7Native', strip.module]]) {
  check(N.pinned(name, 'bin-runtime') === part.runtime && N.pinned(name, 'bin') === part.bin, `N0: out/v7/${name}.{bin,bin-runtime} = сборка`);
  check(part.runtime.length / 2 <= 24576, `N0: ${name} — код в сети ${part.runtime.length / 2} байт ≤ EIP-170`);
}
check(strip.engine.runtime === N.v6engine, 'N0: движок v7 = движок v6 (out/v6/ArbExecutorV6Engine.bin-runtime) побайтно');
await core(strip, true, 'код в сети');
await core(text, false, 'с текстами');
// Критик 584 (В2): те же N1–N4 и I1–I3 на КОДАХ В СЕТИ менеджеров (Ethereum PoolManager; BSC Vault / CL / Bin).
await core(strip, true, 'код в сети, PoolManager из сети Ethereum', true);
await cases(text);
await infinity(strip, true, 'код в сети BSC');
await infinity(text, false, 'с текстами BSC');
await infinity(strip, true, 'код в сети BSC, Vault / CL / Bin из сети', true);
await flashV7(strip);
console.log('ВСЕ ПРОВЕРКИ ПРОШЛИ');
