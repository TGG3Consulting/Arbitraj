# Запись решения 581 (YieldBasis cryptopool v3.0.0, POLICY = YBOraclizedPolicy@201be44) на блоке H через публичный узел
# Ethereum (только чтение). Запуск из этой папки: python rec_yb_v3.py [блок] [адрес узла] (rpc.py — ../qpause_581_llamma, yb_crypto.py рядом).
# Геттеры пула и политики, код политики, get_dy обеих сторон и fee_calc пула на балансах после каждого обмена.
import json,gzip,hashlib,sys,os
sys.path.insert(0,'../qpause_581_llamma'); sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import rpc as _r
if len(sys.argv)>2: _r.URL=sys.argv[2]
from rpc import *
import yb_crypto as y
POOLS=['0x313698667d7fdd6789a9bc70821309ff891e729a','0x862cb4e988fb66e72f128d1183829f8c05b6c6a0',
       '0x4f52c3a81e33521e5a9a47fd9d3be475d2279c2e','0x656341ef90b622c6634e0573772ffb7f3669b9f3']
G=['precisions()','price_scale()','A()','gamma()','D()','future_A_gamma_time()','last_timestamp()','packed_fee_params()','MATH()','VIEW()','POLICY()']
P=['is_killed()','config()','state()','cached_A()','get_report()']
H=int(sys.argv[1]) if len(sys.argv)>1 else int(rpc('eth_blockNumber',[]),16)-3
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}; ts=int(blk['timestamp'],16)
out={'source':URL+' (только чтение)','block':H,'hash':blk['hash'],'timestamp':ts,'pools':[]}
ok=bad=0; seen={}
for cp in POOLS:
    g=dict(zip(G,batch([call(cp,sel(n),tag) for n in G])))
    for i in (0,1):
        g['balances(uint256)%d'%i]=rpc('eth_call',[{'to':cp,'data':'0x'+sel('balances(uint256)')+enc_u(i)},tag])
        g['coins(uint256)%d'%i]=rpc('eth_call',[{'to':cp,'data':'0x'+sel('coins(uint256)')+enc_u(i)},tag])
    pol='0x'+g['POLICY()'][-40:]
    p={'cryptopool':cp,'getters':g,'policy':dict(zip(P,batch([call(pol,sel(n),tag) for n in P]))),'policyCode':rpc('eth_getCode',[pol,tag]),'points':[]}
    ps=int(g['price_scale()'],16)
    for side in (0,1):
        # стейбл 0,01 … 5·10⁶; актив — те же суммы по price_scale, в единицах его decimals
        pr=int(g['precisions()'][66:130],16)
        usd=[m*10**(18+e) for e in range(-2,7) for m in (1,5)]
        qs=[u if side==0 else u*10**18//ps//pr for u in usd]; qs=[q for q in qs if q>0]
        r=batch([call(cp,sel('get_dy(uint256,uint256,uint256)')+enc_u(side)+enc_u(1-side)+enc_u(q),tag) for q in qs])
        mine=[y.get_dy_v3(p,side,q,ts) if isinstance(x,str) else None for q,x in zip(qs,r)]
        fc=batch([call(cp,sel('fee_calc(uint256[2])')+enc_u(m[3][0])+enc_u(m[3][1]),tag) for m in mine if m]); fc=iter(fc)
        pts=[]
        for q,x,m in zip(qs,r,mine):
            f=next(fc) if m else None; pts.append([str(q),x,f])
            if not m: continue
            good=m[0]==int(x,16) and m[1]==int(f,16); ok+=good; bad+=not good
            seen.setdefault((cp[:6],side),[]).append((int(f,16),m[2]))
            if not good: print('DIFF',cp,side,q,int(x,16),m[:3],int(f,16),file=sys.stderr)
        p['points'].append(pts)
    out['pools'].append(p)
for k_,v in seen.items(): print(k_,sorted(set(v)),file=sys.stderr)
name=f'yb_v3_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(json.dumps(out,sort_keys=True).encode())
print(name,hashlib.sha256(open(name,'rb').read()).hexdigest(),'ok',ok,'bad',bad)
