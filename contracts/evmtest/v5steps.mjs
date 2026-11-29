// Файл: contracts/evmtest/v5steps.mjs
// Что делает: T488-03 — сценарии шагов исполнителя v5 (решение 488) с официальным кодом протоколов, по одному файлу на шаг:
//   AERO_BASIC = 26 (aero_basic.mjs), BALANCER_V3_BUF = 27 (balancerv3_buf.mjs), CURVE_ETH = 28 (curve_eth.mjs),
//   BASIN = 29 (basin.mjs), WOMBAT = 30 (wombat.mjs), SHELL = 31 (shell.mjs). Каждый — обе стороны на коде contracts/out/
//   (байт в байт код в сети, без текстов откатов) и на сборке с текстами (причины откатов), доли, первый шаг, защита и
//   «kind» у исполнителя v4 (out/v4). Возвращает записи успешных шагов на коде out/ — run.mjs пишет их в
//   tests/data/executor_v5_evm_2026-11-28/v5_steps.json.
// Кто вызывает: contracts/evmtest/run.mjs.
// От чего зависит: aero_basic.mjs, balancerv3_buf.mjs, curve_eth.mjs, basin.mjs, wombat.mjs, shell.mjs.
// Настройки: нет.

import { aeroBasic } from './aero_basic.mjs';
import { balancerv3Buf } from './balancerv3_buf.mjs';
import { curveEth } from './curve_eth.mjs';
import { basin } from './basin.mjs';
import { wombat } from './wombat.mjs';
import { shell } from './shell.mjs';

/// Все сценарии v5 по порядку номеров шагов. Возвращает { aero_basic, balancer_v3_buf, curve_eth, basin, wombat, shell }.
/// Ошибки: исключение первой непрошедшей проверки (check).
export async function v5steps() {
  return {
    aero_basic: await aeroBasic(),
    balancer_v3_buf: await balancerv3Buf(),
    curve_eth: await curveEth(),
    basin: await basin(),
    wombat: await wombat(),
    shell: await shell(),
  };
}
