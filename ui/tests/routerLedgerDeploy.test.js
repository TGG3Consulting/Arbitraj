// Решение 580: карточка RouterLedgerAdapter (ui/src/assets/router-ledger-ethereum.json) принимается профилем sashimiswap
// вида наблюдения и вида шага; расхождение профиля или кода создания — отказ; у вида наблюдения dex.router = Router02
// не блокирует размещение и заменяется адресом адаптера с условием на прежнее значение.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {loadPlan} from '../src/lib/walletDeployment.js';
import {deploymentScope} from '../src/lib/deploymentScope.js';
import {ledgerPlaced} from '../src/lib/routerLedgerDeploy.js';

const read=file=>JSON.parse(readFileSync(new URL(file,import.meta.url)));
const plan=read('../src/assets/router-ledger-ethereum.json');
const row=read('../../config/first_run_dex.json').find(r=>r.id==='sashimiswap' && r.chain_id===1).settings;
for(const kind of ['v2_router_ledger','v2_router_ledger_v5']){
  const settings={kind,chainId:1,market:row['dex.factory'],routerHash:row['dex.router_runtime_hash'],
    officialRouter:row['dex.router'],hashes:row['dex.module_runtime_hashes']};
  test('sashimiswap ('+kind+') checks the factory, Router02, constructor and accepted runtime',async()=>{
    assert.equal(await loadPlan(settings,plan),plan);
    for(const change of [{chainId:8453},{hashes:[]},{market:plan.router},{routerHash:plan.runtimeKeccak},{kind:'memebox_v5'}]){
      await assert.rejects(loadPlan({...settings,...change},plan));
    }
    await assert.rejects(loadPlan(settings,{...plan,data:plan.data.slice(0,-2)+'ff'}));
  });
}
test('observation profile keeps Router02 as the replaced value of dex.router',()=>{
  assert.equal(ledgerPlaced('v2_router_ledger',row['dex.router']),null);
  assert.equal(ledgerPlaced('v2_router_ledger_v5','0xabc'),'0xabc');
  const scope=deploymentScope({},()=>({id:'sashimiswap',kind:'v2_router_ledger',key:'router-ledger-create:1:sashimiswap',
    venue:'eth_dex',settings:{},router:null,previous:row['dex.router']}));
  const writes=[];
  scope.install('module',(...args)=>writes.push(args));
  assert.deepEqual(writes,[['dex.router',{kind:'Dex',id:'sashimiswap'},'module',row['dex.router']]]);
});
