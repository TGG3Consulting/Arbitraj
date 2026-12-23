# Порт get_dy cryptopool YieldBasis на Python (сверка при записи): StableswapMath, TwocryptoView, комиссия v2.1.0d и
# политика YBOraclizedPolicy@201be44 (v3.0.0). Используют rec_yb_v3.py.
import math
M=2**256
def chk(v):
    if v<0 or v>=M: raise OverflowError
    return v
def get_y(A,g,xp,D,i):
    S=0; c=D; Ann=A*2
    for k in range(2):
        if k!=i: x=xp[k]; S=chk(S+x); c=chk(c*D)//chk(x*2)
    c=chk(chk(c*D)*10000)//chk(Ann*2)
    b=chk(S+chk(D*10000)//Ann); y=D
    for _ in range(255):
        yp=y; y=chk(chk(y*y)+c)//chk(chk(chk(2*y)+b)-D)
        if abs(y-yp)<=1: return y
    raise Exception('nc')
def newton_D(A,g,xp):
    S=xp[0]+xp[1]
    if S==0: return 0
    D=S; Ann=A*2
    for _ in range(255):
        DP=D
        for x in xp: DP=chk(DP*D)//x
        DP//=4; Dp=D
        D=chk((chk(Ann*S)//10000+DP*2)*D)//chk(chk((Ann-10000)*D)//10000+3*DP)
        if abs(D-Dp)<=1: return D
    raise Exception('nc')
def fee(packed,xp):
    mid=(packed>>128)&(2**64-1); out=(packed>>64)&(2**64-1); fg=packed&(2**64-1)
    B=chk(xp[0]+xp[1]); B=chk(chk(chk(10**18*4)*xp[0])//B*xp[1])//B
    B=chk(fg*B)//chk(chk(chk(fg*B)//10**18+10**18)-B)
    return chk(chk(mid*B)+chk(out*(10**18-B)))//10**18
def nofee(p,i,dx):
    h=lambda n:int(p['getters'][n],16)
    pr=bytes.fromhex(p['getters']['precisions()'][2:]); prec=[int.from_bytes(pr[0:32],'big'),int.from_bytes(pr[32:64],'big')]
    xp=[h('balances(uint256)0'),h('balances(uint256)1')]; ps=h('price_scale()'); A=h('A()'); g=h('gamma()'); D=h('D()')
    if h('future_A_gamma_time()')>h('last_timestamp()'):
        D=newton_D(A,g,[xp[0]*prec[0], xp[1]*ps*prec[1]//10**18])
    j=1-i; xp[i]=chk(xp[i]+dx)
    xp=[chk(xp[0]*prec[0]), chk(chk(xp[1]*ps)*prec[1])//10**18]
    y=get_y(A,g,xp,D,j)
    assert y<xp[j]
    dy=xp[j]-y-1; xp[j]=y
    if j>0: dy=chk(dy*10**18)//ps
    dy//=prec[j]
    return dy,xp
def w(p,n): b=bytes.fromhex(p['policy'][n][2:]); return [int.from_bytes(b[k:k+32],'big') for k in range(0,len(b),32)]
def get_p(xp,D,A):
    ann=A*2%M; dr=D//4
    for x in xp: dr=chk(dr*D)//x
    a=chk(ann*xp[0])//10000
    return chk(10**18*(a+chk(dr*xp[0])//xp[1]))//(a+dr)
def policy_fee(p,xp,ts):
    """YBOraclizedPolicy.get_fee(xp): (комиссия, ветка)."""
    if w(p,'is_killed()')[0]: return 0,'killed'
    c=w(p,'config()'); base,cap,fb,relax=c[:4]
    s=w(p,'state()'); ps,old,D=s[3],s[4:6],s[6]
    if not((xp[0]>old[0] and xp[1]<old[1]) or (xp[0]<old[0] and xp[1]>old[1])): return fb,'не обмен'
    asset,price,obs=w(p,'get_report()'); t=ts*10**6; age=t-min(t,obs)
    if asset==0 or age>=relax*10**6: return fb,'отчёт стар'
    if D==0 or D!=int(p['getters']['D()'],16): return fb,'D'
    if price==0: return fb,'курс'
    i=0 if xp[0]>old[0] else 1; o=1-i
    vi=xp[i]-old[i]; vo=old[o]-xp[o]
    if i==1: vi=chk(vi*price)//ps
    else: vo=chk(vo*price)//ps
    if vi>=vo: return fb,'нет выгоды'
    edge=10**10-chk(vi*10**10)//vo
    if edge==0: return fb,'нет выгоды'
    fresh=min(fb,base+cap*(edge-min(edge,base))//10**18)
    f=fresh if age==0 or fresh==fb else fresh+math.isqrt((fb-fresh)**2*age//(relax*10**6))+1
    if f>=fb or 0 in xp: return fb,'без скидки'
    A=w(p,'cached_A()')[0]; b=get_p(old,D,A)*ps//10**18; a=get_p(xp,D,A)*ps//10**18
    ok=(b<a<=price) if i==0 else (b>a>=price)
    return (f,'скидка') if ok else (fb,'мимо отчёта')
def pool_fee(p,xp,ts):
    f,why=policy_fee(p,xp,ts)
    if f==0: f=fee(int(p['getters']['packed_fee_params()'],16),xp)
    return min(10**10,max(10**5,f)),why
def get_dy_v3(p,i,dx,ts):
    dy,xp=nofee(p,i,dx); f,why=pool_fee(p,xp,ts)
    return dy-chk(f*dy)//10**10,f,why,xp
