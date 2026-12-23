# Запись решения 581 (Б1): два блока узла Ethereum — фоновый N и блок перед сделкой H — со всеми чтениями загрузчиков
# YieldBasis (cryptopool v2.1.0d, v3.0.0, VirtualPool), LLAMMA (v1, V2, 0.3.7), Ambient и Fluid DEX Lite (только чтение).
# Запуск из этой папки: python rec_order.py live|ambient|fluid [N] [H]; RPC_URL — архивный узел (Ambient — до блока 26 584 873, где
# площадка включила безопасный режим; пары Fluid живые на 25 928 9xx).
import json,gzip,hashlib,sys,os
from node import *
import order_kinds as kd
if os.environ.get('RPC_URL'): r.URL=os.environ['RPC_URL']
CFG={e['id']:e['settings'] for e in json.load(open('../../../config/first_run_dex.json'))}
mode=sys.argv[1]
N=int(sys.argv[2]) if len(sys.argv)>2 else int(r.rpc('eth_blockNumber',[]),16)-8
H=int(sys.argv[3]) if len(sys.argv)>3 else N+4
bn,bh=Block(N),Block(H)
def one(t,d): return bn.view(t,d)
def dec(t): return u(r.rpc('eth_call',[{'to':t,'data':'0x'+sel('decimals()')},bn.tag]))
WETH='0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2'
cases=[]
def add(dex,title,f,c,manager,id_,usdt,coin,decs):
    c=dict(c,usd=CFG[dex]['dex.pmm_ladder_usd']); was=f(bn,None,c); now=f(bh,was,c)
    cases.append({'title':title,'dex':dex,'manager':manager,'id':id_,'usdt':usdt,'coin':coin,'decimals':decs})
    print(title,was and was.get('active'),now and now.get('active'),file=sys.stderr)
def llamma(dex,reg,amm,slots):
    fac=CFG[dex]['dex.factory']; cnt=u(one(fac,sel('n_collaterals()' if reg=='mint' else 'market_count()')))
    for i in range(cnt):
        x=one(fac,sel('markets(uint256)' if reg=='v2' else 'amms(uint256)')+enc_u(i))
        if any(adr(x,j)==amm for j in range(len(x)//64)): break
    else: raise SystemExit('нет рынка '+amm)
    coins=[adr(one(amm,sel('coins(uint256)')+enc_u(j))) for j in (0,1)]; d=[dec(t) for t in coins]
    id_='0x'+bytes(4).hex()+i.to_bytes(8,'big').hex()+amm[2:]
    add(dex,f'llamma-{reg}',kd.llamma,{'factory':fac,'index':i,'amm':amm,'registry':reg,'dec':d[0],'slots':slots},amm,id_,coins[0],coins[1],d)
if mode=='live':
    y=CFG['yield-basis-ethereum']; fac=y['dex.factory']; stable=adr(one(fac,sel('STABLECOIN()')))
    for title,i,role in (('yb-crypto-v2',3,0),('yb-crypto-v3',7,0),('yb-virtual',3,2)):
        m=one(fac,sel('markets(uint256)')+enc_u(i)); asset,cp,vp=adr(m),adr(m,1),adr(m,5); venue=cp if role==0 else vp
        id_='0x'+bytes(3).hex()+i.to_bytes(8,'big').hex()+'%02x'%role+venue[2:]
        add('yield-basis-ethereum',title,kd.yb,{'factory':fac,'index':i,'role':role},cp,id_,stable,asset,[18,dec(asset)])
    V1=[2,4,5,6,7,8,9,12,13,14]; V37=[2,4,5,6,7,8,9,12,13,14,15]; V2=[1,2,3,4,5,6,7,8,9,10,11]
    llamma('curve-llamalend-ethereum','lending','0x8eede294459efaff55d580bc95c98306ab03f0c8',V1)
    llamma('curve-llamma-mint-ethereum','mint','0x136e783846ef68c8bd00a3369f787df8d683a696',V37)
    llamma('curve-llamalend-v2-ethereum','v2','0xbf6f64b741164c26023f97faaea8e02453c27442',V2)
elif mode=='ambient':
    a=CFG['ambient-ethereum']; roles=dict(x.split()[:2] for x in a['dex.ambient_roles']); usdc='0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48'
    zero='0x'+'0'*40; pid='0x'+k(bytes(12)+bytes(20)+bytes(12)+bytes.fromhex(usdc[2:])+(420).to_bytes(32,'big')).hex()
    add('ambient-ethereum','ambient',kd.ambient,{'roles':roles,'base':zero,'quote':usdc,'index':420,'id':pid,'dec':6},roles['dex'],pid,usdc,WETH,[6,18])
else:
    f=CFG['fluid-dex-lite-ethereum']; core,res=f['dex.factory'],f['dex.quoter']; d=bytes.fromhex(one(res,sel('getAllDexes()'))[2:])
    for i in range(int.from_bytes(d[32:64],'big')):
        o=64+i*96; t0,t1,salt=['0x'+d[o+a:o+b].hex() for a,b in ((12,32),(44,64),(64,96))]
        if int(t0,16)==int('ee'*20,16) or int(t1,16)==int('ee'*20,16): continue
        id_='0x'+k(d[o:o+96])[:8].hex()+i.to_bytes(24,'big').hex(); decs=[dec(t0),dec(t1)]
        add('fluid-dex-lite-ethereum',f'fluid-{i}',kd.fluid,{'core':core,'resolver':res,'index':i,'token0':t0,'token1':t1,'salt':salt,'decs':decs,'idx':0},core,id_,t0,t1,decs)
code=dict(bn.code); assert all(code.get(a,c)==c for a,c in bh.code.items()),'код сменился'; code.update(bh.code)
def dump(b):
    calls={}
    for (t,d_),x in b.calls.items(): calls.setdefault(t,{})['0x'+d_]=x
    st={}
    for (a,s),x in b.storage.items(): st.setdefault(a,{})[s]=x
    return {'header':b.head,'calls':calls,'storage':st}
blocks={str(N):dump(bn),str(H):dump(bh)}
stops=[]
if mode=='ambient':  # обмен остановлен: безопасный режим; он снят, но обработчиков уже нет — только чтения привязки
    for n in (26584873,26588797):
        b=Block(n); kd.ambient(b,'stop',{'roles':roles}); blocks[str(n)]=dump(b); stops.append(n)
        assert all(code[a]==c for a,c in b.code.items())
out={'source':r.URL+' (только чтение)','cases':cases,'code':code,'blocks':blocks,'stops':stops,'n':N,'h':H,'tickWords':kd.WORDS}
name=f'order_{mode}_{N}_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f_: f_.write(json.dumps(out,sort_keys=True).encode())
print(name,hashlib.sha256(open(name,'rb').read()).hexdigest(),os.path.getsize(name),{t:len(b.calls) for t,b in (('n',bn),('h',bh))})
