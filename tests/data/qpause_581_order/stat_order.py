# Решение 581 (Б1, п. 4): как часто формула фона не собирается перед сделкой. Пары блоков (фон b − зазор, сделка b) шагом назад от H:
# Ambient — слова по списку фона (plan, как pools/ambient_formula.rs) при разной dex.load_batch, порт calcImpact идёт только по ним;
# LLAMMA — сдвиг active_band, смена оракула, у V2 — смена prev_p_o_time (обмен); YieldBasis — смена MATH, VIEW, POLICY.
# Только чтение, архивный узел. Запуск из этой папки: RPC_URL=… python stat_order.py [пар] [шаг] [зазор] [H]
import sys,os
for p in ('qpause_581_llamma','qpause_581_ambient'): sys.path.insert(0,'../'+p)
import rpc as r
from rpc import sel,enc_u,k
import croc_census as cr
if os.environ.get('RPC_URL'): r.URL=os.environ['RPC_URL']
DEX='0xaaaaaaaaa24eeeb8d57d431224f73832bc34f688'
PO={'USDC':'a0b86991c6218b36c1d19d4a2e9eb0ce3606eb48','USDT':'dac17f958d2ee523a2206206994597c13d831ec7'}
W=4
M3='0xca11bde05977b3631167028862be2a173976ca11'
def enc(calls):
    heads=[];tail=b'';n=len(calls)
    for t,d in calls:
        d=bytes.fromhex(d); heads.append(n*32+len(tail))
        tail+=bytes(12)+bytes.fromhex(t[2:])+(1).to_bytes(32,'big')+(96).to_bytes(32,'big')+len(d).to_bytes(32,'big')+d+bytes(-len(d)%32)
    return sel('aggregate3((address,bool,bytes)[])')+enc_u(32)+enc_u(n)+''.join(enc_u(x) for x in heads)+tail.hex()
def mc(calls,tag):
    if not calls: return []
    x=r.rpc('eth_call',[{'to':M3,'data':'0x'+enc(calls)},tag])
    if not isinstance(x,str): raise Exception(x)
    b=bytes.fromhex(x[2:]); w=lambda o:int.from_bytes(b[o:o+32],'big'); base=64; out=[]
    for i in range(len(calls)):
        o=base+w(base+32*i); ok=w(o); p=o+w(o+32); l=w(p); out.append(b[p+32:p+32+l] if ok else None)
    return out
class Miss(Exception): pass
def rd(slots,tag): return {s:int.from_bytes(x,'big') for s,x in zip(slots,mc([(DEX,sel('readSlot(uint256)')+enc_u(s)) for s in slots],tag))}
def plan(h,w):
    s=cr.slot_of(h,65551); spec=int.from_bytes(k(h+(65545).to_bytes(32,'big')),'big'); out=[spec,s,s+1]
    if s not in w: return out
    t=cr.tick_at(w[s]&cr.U128); mid=t>>8; far=[]; lob=set()
    for m in range(mid-W,mid+W+1):
        f=m<<8; term=cr.slot_of(cr.k(h+cr.be(m,2)),cr.TERM); lob.add(m>>8); far.append((max(f-t,t-f-255,0),term)); bm=w.get(term,0)
        far+=[(abs(f+i-t),cr.slot_of(cr.k(h+cr.be(f+i,3)),cr.LVL)) for i in range(256) if bm>>i&1]
    far.sort(key=lambda x:x[0])
    return out+[cr.slot_of(cr.k(h+cr.be(l,1)),cr.MEZZ) for l in sorted(lob)]+[x[1] for x in far]
def state(h,tag):
    w={}
    for _ in range(3):
        n=[x for x in plan(h,w) if x not in w]
        if n: w.update(rd(n,tag))
    return w
def reach(h,w,buy,qs):
    s=cr.slot_of(h,65551); spec=w[int.from_bytes(k(h+(65545).to_bytes(32,'big')),'big')]
    def read(x):
        if x not in w: raise Miss
        return w[x]
    n=0
    for q in qs:
        c=cr.Curve(w[s]&cr.U128,w[s]>>128,w[s+1]&cr.U128,(w[s+1]>>128)&(2**64-1),w[s+1]>>192)
        try: b,qf,_=cr.calc_impact(read,h,(spec>>8)&0xffff,(spec>>24)&0xff,c,buy,buy,q,cr.MAX_SQRT-1 if buy else cr.MIN_SQRT); n+=1; last=-(qf if buy else b)
        except Miss: break
    return n
s256=lambda v:v-2**256 if v>=2**255 else v
pairs=int(sys.argv[1]); step=int(sys.argv[2]); gap=int(sys.argv[3]); H=int(sys.argv[4])
LL={'lend-8eed':'0x8eede294459efaff55d580bc95c98306ab03f0c8','lend-afca':'0xafca625321df8d6a068bdd8f1585d489d2acf11b','lend-ed32':'0xed325262f54b2987e74436f4556a27f748146da1','mint-136e':'0x136e783846ef68c8bd00a3369f787df8d683a696','mint-fa96':'0xfa96ad0a9e64261db86950e2da362f5572c5c6fd','v2-bf6f':'0xbf6f64b741164c26023f97faaea8e02453c27442','v2-6379':'0x63791be4985992580f84dae105bcc0e15c282d1f'}
YB=['0x313698667d7fdd6789a9bc70821309ff891e729a','0x862cb4e988fb66e72f128d1183829f8c05b6c6a0','0x4f52c3a81e33521e5a9a47fd9d3be475d2279c2e','0x656341ef90b622c6634e0573772ffb7f3669b9f3']
def ll(tag,num):
    g=('active_band','min_band','max_band','price_oracle_contract')
    v=mc([(a,sel(x+'()')) for a in LL.values() for x in g]+[(p,sel(x+'()')) for p in YB for x in ('MATH','VIEW','POLICY')],tag)
    pt=[r.rpc('eth_getStorageAt',[LL[n],'0xb',tag]) for n in LL if n.startswith('v2')]
    return v,pt
res={}; info={}; lls={n:dict(pairs=0,active=0,maxd=0,oracle=0,trade=0) for n in LL}; ybs=0; done=0
for i in range(pairs):
    b=H-i*step; tags=[]
    for bl in (b-gap,b):
        blk=r.rpc('eth_getBlockByNumber',[hex(bl),False]); tags.append({'blockHash':blk['hash'],'requireCanonical':True})
    try:
        for name,a in PO.items():
            h=k(bytes(32)+bytes(12)+bytes.fromhex(a)+(420).to_bytes(32,'big')); prev,w=state(h,tags[0]),state(h,tags[1])
            I=info.setdefault(name,dict(word=0,map=0,mx=0)); s=cr.slot_of(h,65551); p1=plan(h,prev); I['mx']=max(I['mx'],len(p1))
            I['word']+=(cr.tick_at(w[s]&cr.U128)>>8)!=(cr.tick_at(prev[s]&cr.U128)>>8); I['map']+=set(plan(h,w))!=set(p1)
            full=dict(w); need=[x for x in p1 if x not in w]; full.update(rd(need,tags[1]) if need else {})
            for width in (20,50,200):
                a1=p1[:width-4]; got={x:full[x] for x in a1}; q=p1[len(a1):]+[x for x in plan(h,got) if x not in set(p1)]
                a2=q[:width-4]; miss=[x for x in a2 if x not in full]; full.update(rd(miss,tags[1]) if miss else {}); got.update({x:full[x] for x in a2})
                for side,qs in ((False,[10**6*x for x in (1,10,100,1000)]),(True,[int(3e14)*x for x in (1,10,100,1000)])):
                    z=res.setdefault(name,{}).setdefault(width,[0,0,0]); z[0]+=1; n=reach(h,got,side,qs); f=reach(h,w,side,qs); z[1]+=n<f; z[2]+=n<2<=f
    except Exception as e: print('ambient',b,repr(e)[:120]); 
    (v0,p0),(v1,p1_)=ll(tags[0],0),ll(tags[1],0); done+=1
    for j,n in enumerate(LL):
        A,Z=v0[4*j:4*j+4],v1[4*j:4*j+4]
        if not A[0] or not Z[0]: continue
        d=abs(s256(int.from_bytes(A[0],'big'))-s256(int.from_bytes(Z[0],'big'))); q=lls[n]; q['pairs']+=1; q['active']+=d>0; q['maxd']=max(q['maxd'],d); q['oracle']+=A[3]!=Z[3]
    for n,x,y in zip([n for n in LL if n.startswith('v2')],p0,p1_): lls[n]['trade']+=x!=y
    ybs+=v0[4*len(LL):]!=v1[4*len(LL):]
print('пар',done,'шаг',step,'зазор',gap,'до',H); print(info); print(res); print(lls); print('yb сменилось',ybs)
