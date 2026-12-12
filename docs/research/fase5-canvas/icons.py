"""Ícones do canvas da Fase 5: uma definição por ação, desenhada em traço (SVG) ou em pixel (PIL)."""
import math
from PIL import Image, ImageDraw

# Cada primitiva: (parte, tipo, args...). Coordenadas numa grade de 24.
I = {
 'ditado': [('body','rect',9,3,6,11,3),('body','arc',12,11,6.5,0,180),('body','line',12,17.5,12,21),('body','line',8.5,21,15.5,21)],
 'copiar': [('back','pline',[(5,15),(5,5.5),(6,4.5),(15,4.5)]),('front','rect',9,9,11,11,2)],
 'colar': [('board','rect',5,4.5,14,16.5,2),('board','rect',9,2.5,6,4,1),('sheet','line',9,11,15,11),('sheet','line',9,15,13,15)],
 'excluir': [('lid','line',4,7,20,7),('lid','pline',[(10,7),(10,4),(14,4),(14,7)]),('body','pline',[(6,7),(7,20),(17,20),(18,7)]),('body','line',10,11,10,16.5),('body','line',14,11,14,16.5)],
 'historico': [('face','circle',12,12,8.5),('hand','line',12,12,12,7),('hand2','line',12,12,15.5,14)],
 'ia': [('star','poly',[(12,3),(13.9,8.1),(19,10),(13.9,11.9),(12,17),(10.1,11.9),(5,10),(10.1,8.1)]),('star2','poly',[(18.5,15),(19.2,16.8),(21,17.5),(19.2,18.2),(18.5,20),(17.8,18.2),(16,17.5),(17.8,16.8)])],
 'tela': [('body','rect',3,7,18,13,2.5),('body','pline',[(8,7),(9.5,4.5),(14.5,4.5),(16,7)]),('lens','circle',12,13.5,3.5)],
 'regiao': [('corners','pline',[(3,8),(3,3),(8,3)]),('corners','pline',[(16,3),(21,3),(21,8)]),('corners','pline',[(21,16),(21,21),(16,21)]),('corners','pline',[(8,21),(3,21),(3,16)]),('inner','rect',8,8,8,8,1)],
 'ocr': [('corners','pline',[(3,7),(3,3),(7,3)]),('corners','pline',[(17,3),(21,3),(21,7)]),('corners','pline',[(21,17),(21,21),(17,21)]),('corners','pline',[(7,21),(3,21),(3,17)]),('text','line',8,9,16,9),('text','line',12,9,12,16),('scan','line',5,12,19,12)],
 'contagotas': [('body','line',13,11,5.5,18.5),('body','poly',[(14.5,4.5),(19.5,9.5),(17,12),(12,7)]),('body','line',11,9,15,13),('drop','circle',4.5,20.8,1.3)],
 'apps': [('a1','rect',4,4,6.5,6.5,1.5),('a2','rect',13.5,4,6.5,6.5,1.5),('a3','rect',4,13.5,6.5,6.5,1.5),('a4','rect',13.5,13.5,6.5,6.5,1.5)],
 'config': [('gear','circle',12,12,3),('gear','circle',12,12,7)]+[('gear','line',12+7*math.cos(math.radians(a)),12+7*math.sin(math.radians(a)),12+10*math.cos(math.radians(a)),12+10*math.sin(math.radians(a))) for a in range(0,360,45)],
 'recortar': [('a','circle',6,17.5,2.6),('a','circle',18,17.5,2.6),('b','line',8,15.6,19,4),('b','line',16,15.6,5,4)],
 'teclado': [('a','rect',2.5,6,19,12,2),('b','line',6,10,6.01,10),('b','line',10,10,10.01,10),('b','line',14,10,14.01,10),('b','line',18,10,18.01,10),('b','line',8,14,16,14)],
 'globo': [('a','circle',12,12,9),('a','line',3,12,21,12),('b','path','M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18')],
 'play': [('a','poly',[(8,5),(19,12),(8,19)])],
 'mais': [('a','line',12,5,12,19),('a','line',5,12,19,12)],
 'resumir': [('a','line',4,6,20,6),('a','line',4,12,16,12),('a','line',4,18,11,18)],
 'gaveta': [('lid','pline',[(3,9),(3,6),(9,6),(11,8),(21,8),(21,11)]),('body','rect',3,10,18,10,1.5)],
}
NOMES = {'ditado':'Ditado','copiar':'Copiar','colar':'Colar','excluir':'Excluir','historico':'Histórico','ia':'Texto com IA',
 'tela':'Capturar tela','regiao':'Capturar região','ocr':'Texto da tela','contagotas':'Conta-gotas','apps':'Apps','config':'Configurações','gaveta':'Gaveta'}
FECHADAS = {'rect','circle','poly'}

def _pts(p): return ' '.join(f'{x:g},{y:g}' for x,y in p)

def _el(t, a, fill):
    if t=='rect':
        x,y,w,h,r=a; return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" fill="{fill}"/>'
    if t=='circle':
        cx,cy,r=a; return f'<circle cx="{cx}" cy="{cy}" r="{r}" fill="{fill}"/>'
    if t=='line':
        x1,y1,x2,y2=a; return f'<line x1="{x1:.2f}" y1="{y1:.2f}" x2="{x2:.2f}" y2="{y2:.2f}"/>'
    if t=='pline': return f'<polyline points="{_pts(a[0])}" fill="none"/>'
    if t=='poly': return f'<polygon points="{_pts(a[0])}" fill="{fill}"/>'
    if t=='path': return f'<path d="{a[0]}" fill="none"/>'
    if t=='arc':
        cx,cy,r,a0,a1=a
        p=lambda d:(cx+r*math.cos(math.radians(d)),cy+r*math.sin(math.radians(d)))
        x0,y0=p(a0);x1,y1=p(a1)
        return f'<path d="M{x1:.2f} {y1:.2f}A{r} {r} 0 0 1 {x0:.2f} {y0:.2f}" fill="none" transform="rotate(180 {cx} {cy})"/>'
    raise ValueError(t)

def stroke(name, color, size=24, sw=1.8, fill='none', cap='round', cls='', extra=''):
    """Ícone de traço. `fill` pinta as formas fechadas (duotone). Cada parte vira um <g class="p-parte">."""
    parts={}
    for prim in I[name]:
        part,t,*a=prim
        f=fill if t in FECHADAS else 'none'
        if name=='ia' or (name=='contagotas' and part=='drop'): f=color if fill=='none' else fill
        if name=='play': f='none'
        parts.setdefault(part,[]).append(_el(t,a,f))
    body=''.join(f'<g class="p-{k}">{"".join(v)}</g>' for k,v in parts.items())
    join='round' if cap=='round' else 'miter'
    return (f'<svg class="ic ic-{name} {cls}" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="{color}" '
            f'stroke-width="{sw}" stroke-linecap="{cap}" stroke-linejoin="{join}" aria-hidden="true" {extra}>{body}</svg>')

def _raster(name, grid, sw):
    k=8; S=grid*k; sc=S/24
    im=Image.new('L',(S,S),0); d=ImageDraw.Draw(im); w=max(1,round(sw*sc))
    for part,t,*a in I[name]:
        if t=='rect':
            x,y,ww,hh,r=a; d.rounded_rectangle([x*sc,y*sc,(x+ww)*sc,(y+hh)*sc],radius=r*sc,outline=255,width=w)
        elif t=='circle':
            cx,cy,r=a
            if name=='contagotas': d.ellipse([(cx-r)*sc,(cy-r)*sc,(cx+r)*sc,(cy+r)*sc],fill=255)
            else: d.ellipse([(cx-r)*sc,(cy-r)*sc,(cx+r)*sc,(cy+r)*sc],outline=255,width=w)
        elif t=='line':
            x1,y1,x2,y2=a; d.line([x1*sc,y1*sc,x2*sc,y2*sc],fill=255,width=w)
        elif t=='pline': d.line([(x*sc,y*sc) for x,y in a[0]],fill=255,width=w,joint='curve')
        elif t=='poly':
            if name=='ia': d.polygon([(x*sc,y*sc) for x,y in a[0]],fill=255)
            else: d.polygon([(x*sc,y*sc) for x,y in a[0]],outline=255,width=w)
        elif t=='arc':
            cx,cy,r,a0,a1=a; d.arc([(cx-r)*sc,(cy-r)*sc,(cx+r)*sc,(cy+r)*sc],a0,a1,fill=255,width=w)
    sm=im.resize((grid,grid),Image.BOX)
    return [[1 if sm.getpixel((x,y))>80 else 0 for x in range(grid)] for y in range(grid)]

_cache={}
def pixel(name, color, size=32, grid=16, sw=2.2, shadow=None, cls=''):
    """Ícone em pixel: a mesma definição rasterizada numa grade pequena, em retângulos nítidos."""
    key=(name,grid,sw)
    if key not in _cache: _cache[key]=_raster(name,grid,sw)
    m=_cache[key]; rects=[]
    for y,row in enumerate(m):
        x=0
        while x<grid:
            if row[x]:
                x0=x
                while x<grid and row[x]: x+=1
                rects.append((x0,y,x-x0))
            else: x+=1
    def draw(c,dx=0,dy=0): return ''.join(f'<rect x="{x+dx}" y="{y+dy}" width="{w}" height="1" fill="{c}"/>' for x,y,w in rects)
    sh=draw(shadow,1,1) if shadow else ''
    return (f'<svg class="ic ic-{name} px {cls}" width="{size}" height="{size}" viewBox="0 0 {grid+ (1 if shadow else 0)} {grid+(1 if shadow else 0)}" '
            f'shape-rendering="crispEdges" aria-hidden="true">{sh}{draw(color)}</svg>')

# Animação de cada ícone no foco: um ciclo curto. Classes .p-* dentro do SVG.
ICON_CSS = '''
.ic g{transform-box:fill-box;transform-origin:center}
.ic-historico .p-hand{transform-box:view-box;transform-origin:12px 12px}
@keyframes icPulse{0%,100%{transform:none}30%{transform:scale(1.18)}60%{transform:scale(.94)}}
@keyframes icFront{0%,100%{transform:none}40%{transform:translate(-3px,-3px)}}
@keyframes icSheet{0%,100%{transform:none}35%{transform:translateY(-4px)}}
@keyframes icLid{0%,100%{transform:none}35%{transform:translateY(-2px) rotate(-22deg)}}
@keyframes icHand{0%{transform:none}100%{transform:rotate(360deg)}}
@keyframes icStar{0%,100%{transform:none}40%{transform:rotate(25deg) scale(1.2)}}
@keyframes icBlink{0%,100%{opacity:1}30%{opacity:.1}60%{opacity:1}}
@keyframes icLens{0%,100%{transform:none}25%{transform:scale(.6)}50%{transform:scale(1.2)}}
@keyframes icCorners{0%,100%{transform:none}40%{transform:scale(1.14)}}
@keyframes icScan{0%,100%{transform:translateY(-5px)}50%{transform:translateY(5px)}}
@keyframes icDrop{0%{transform:none;opacity:1}70%{transform:translateY(4px);opacity:0}71%{transform:none;opacity:0}100%{opacity:1}}
@keyframes icPop{0%,100%{transform:none}40%{transform:scale(.55)}70%{transform:scale(1.12)}}
@keyframes icTurn{0%{transform:none}100%{transform:rotate(90deg)}}
@keyframes icHop{0%,100%{transform:none}35%{transform:translateY(-4px)}}
@keyframes icPx{0%,100%{transform:none}33%{transform:translateY(-3px)}66%{transform:translateY(1px)}}
'''
def icon_anim_css(sel, dur='1.1s', delay='0s', it='1', pixel_mode=False):
    """CSS que roda o ciclo de foco de cada ação dentro de `sel` (ex.: '.foco')."""
    a=lambda kf,ease='cubic-bezier(.3,.7,.3,1)': f'animation:{kf} {dur} {ease} {delay} {it} both'
    if pixel_mode:
        return f'{sel} .ic{{{a("icPx","steps(3,end)")}}}\n'
    rules={'ditado':('.p-body','icPulse'),'copiar':('.p-front','icFront'),'colar':('.p-sheet','icSheet'),'excluir':('.p-lid','icLid'),
           'historico':('.p-hand','icHand'),'ia':('.p-star','icStar'),'tela':('.p-lens','icLens'),'regiao':('.p-corners','icCorners'),
           'ocr':('.p-scan','icScan'),'contagotas':('.p-drop','icDrop'),'config':('.p-gear','icTurn'),'gaveta':('.p-lid','icHop')}
    out=[f'{sel} .ic-{k} {p}{{{a(kf)}}}' for k,(p,kf) in rules.items()]
    out+= [f'{sel} .ic-apps .p-a{n}{{animation:icPop {dur} cubic-bezier(.3,.7,.3,1) calc({delay} + {n*70}ms) {it} both}}' for n in range(1,5)]
    out.append(f'{sel} .ic-ia .p-star2{{animation:icBlink {dur} linear {delay} {it} both}}')
    return '\n'.join(out)+'\n'
