"""Gera os quadros de animação: 11 temas × 4 versões (a do canvas antigo + 3 novas)."""
import math
from themes import T, CW, CX, CY, R, HOT, ITEMS, pos, at, item_html, flexc

P = '6.4s'
O = (2, 16)    # janela de abertura (% do ciclo)
C = (62, 72)   # janela de fechamento
FOC = (28, 60) # foco no item
SEL = (52, 58) # seleção
PIL = (74, 97) # pílula

ID = 'opacity:1;transform:none'

def op(name, **k):
    return dict(name=name, **k)

# ---------- aberturas ----------
OPEN = {
 'pop': dict(inner=[(0, 'opacity:0;transform:translate(var(--dx),var(--dy)) scale(.2)'), (1, ID)], ease='cubic-bezier(.2,.9,.3,1.15)', st=40, label='salta do cursor'),
 'elastic': dict(inner=[(0, 'opacity:0;transform:translate(var(--dx),var(--dy)) scale(.2)'), (.55, 'opacity:1;transform:scale(1.18)'), (.78, 'transform:scale(.94)'), (1, ID)], ease='ease-out', st=55, label='elástico'),
 'fade': dict(inner=[(0, 'opacity:0'), (1, 'opacity:1')], ease='ease-out', st=30, label='esmaece'),
 'drop': dict(inner=[(0, 'opacity:0;transform:translateY(-110px)'), (.6, 'opacity:1;transform:translateY(8px)'), (.8, 'transform:translateY(-4px)'), (1, ID)], ease='ease-in', st=70, label='cai do alto'),
 'type': dict(inner=[(0, 'opacity:0'), (.98, 'opacity:0'), (1, 'opacity:1')], ease='linear', st=110, label='aparece um por vez'),
 'glitch': dict(inner=[(0, 'opacity:0;transform:translate(14px,0)'), (.25, 'opacity:1;transform:translate(-10px,2px)'), (.5, 'opacity:.2;transform:translate(6px,-2px)'), (.75, 'opacity:1;transform:translate(-3px,0)'), (1, ID)], ease='steps(1,end)', st=35, label='falha'),
 'spin': dict(outer=[(0, 'opacity:0;transform:rotate(-140deg) scale(.6)'), (1, ID)], ring=[(0, 'opacity:0;transform:rotate(-140deg) scale(.6)'), (1, ID)], ease='cubic-bezier(.2,.8,.2,1)', st=0, label='gira'),
 'fan': dict(outer=[(0, 'opacity:0;transform:rotate(-70deg)'), (1, ID)], ease='cubic-bezier(.2,.8,.2,1)', st=45, label='abre em leque'),
 'ripple': dict(inner=[(0, 'opacity:0;transform:scale(0)'), (.6, 'opacity:1;transform:scale(1.14)'), (1, ID)], ease='ease-out', st=70, dist=True, label='onda a partir do topo'),
 'spotlight': dict(menu=[(0, 'opacity:0;transform:scale(.93);filter:blur(8px)'), (1, 'opacity:1;transform:none;filter:blur(0px)')], ease='cubic-bezier(.2,.8,.2,1)', st=0, label='holofote'),
 'squash': dict(inner=[(0, 'opacity:0;transform:scale(.2,.2)'), (.45, 'opacity:1;transform:scale(1.25,.78)'), (.65, 'transform:scale(.88,1.14)'), (.82, 'transform:scale(1.05,.96)'), (1, ID)], ease='ease-out', st=50, label='gelatina'),
 'bubble': dict(inner=[(0, 'opacity:0;transform:translateY(60px) scale(.4)'), (.7, 'opacity:1;transform:translateY(-8px) scale(1.06)'), (1, ID)], ease='ease-out', st=70, label='bolhas sobem'),
 'drip': dict(menu=[(0, 'clip-path:circle(0px at 170px 158px)'), (1, 'clip-path:circle(260px at 170px 158px)')], inner=[(0, 'opacity:0;transform:scale(.3)'), (.6, 'opacity:1;transform:scale(1.15)'), (1, ID)], ease='cubic-bezier(.3,1.2,.5,1)', st=40, label='gota que se espalha'),
 'slidedown': dict(menu=[(0, 'opacity:0;transform:translateY(-36px)'), (1, ID)], inner=[(0, 'opacity:0'), (1, 'opacity:1')], ease='cubic-bezier(.2,.8,.2,1)', st=25, label='janela que desce'),
 'keycap': dict(inner=[(0, 'opacity:0;transform:translateY(-10px)'), (.6, 'opacity:1;transform:translateY(3px) scale(.94)'), (1, ID)], ease='ease-out', st=45, label='teclas apertadas'),
 'crt': dict(menu=[(0, 'transform:scale(0,.006);filter:brightness(3)'), (.35, 'transform:scale(1,.006);filter:brightness(3)'), (.75, 'transform:scale(1,1.04);filter:brightness(1.6)'), (1, 'transform:none;filter:brightness(1)')], ease='ease-out', st=0, label='liga o CRT'),
 'scan': dict(menu=[(0, 'clip-path:inset(0 0 100% 0)'), (1, 'clip-path:inset(0 0 0% 0)')], ease='linear', st=0, label='varredura de cima'),
 'rain': dict(inner=[(0, 'opacity:0;transform:translateY(-150px)'), (1, ID)], ease='steps(6,end)', st=90, label='chuva de caracteres'),
 'axis': dict(inner=[(0, 'opacity:0;transform:translate(calc(var(--dx) * -1.3),calc(var(--dy) * -1.3))'), (1, ID)], ease='cubic-bezier(.2,.8,.2,1)', st=50, label='desliza pelos eixos'),
 'rot90': dict(outer=[(0, 'opacity:0;transform:rotate(-90deg) scale(.7)'), (1, ID)], ring=[(0, 'opacity:0;transform:rotate(-90deg)'), (1, ID)], ease='steps(3,end)', st=0, label='quartos de volta'),
 'wipe': dict(menu=[(0, 'clip-path:inset(0 100% 0 0)'), (1, 'clip-path:inset(0 0% 0 0)')], ease='cubic-bezier(.7,0,.2,1)', st=0, label='cortina de cor'),
 'pixelgrow': dict(inner=[(0, 'opacity:0;transform:scale(0)'), (.01, 'opacity:1;transform:scale(0)'), (1, ID)], ease='steps(4,end)', st=60, label='cresce em pixel'),
 'coin': dict(inner=[(0, 'opacity:0'), (.2, 'opacity:1'), (.35, 'opacity:0'), (.5, 'opacity:1;transform:translateY(-14px)'), (.75, 'transform:none'), (.88, 'transform:translateY(-5px)'), (1, ID)], ease='steps(2,end)', st=40, label='insert coin'),
 'sprite': dict(inner=[(0, 'opacity:0;transform:translateY(-140px)'), (.01, 'opacity:1;transform:translateY(-140px)'), (.7, 'transform:translateY(0)'), (.85, 'transform:translateY(-10px)'), (1, ID)], ease='steps(5,end)', st=80, label='sprites caindo'),
 'confetti': dict(menu=[(0, 'opacity:0;transform:scale(.3) rotate(-25deg)'), (.6, 'opacity:1;transform:scale(1.08) rotate(4deg)'), (1, ID)], inner=[(0, 'opacity:0;transform:scale(.2)'), (.7, 'opacity:1;transform:scale(1.2)'), (1, ID)], ease='ease-out', st=40, label='explosão de confete'),
 'wiggle': dict(inner=[(0, 'opacity:0;transform:rotate(-30deg) scale(.4)'), (.5, 'opacity:1;transform:rotate(14deg) scale(1.08)'), (.75, 'transform:rotate(-7deg)'), (1, ID)], ease='ease-out', st=45, label='rabisco'),
 'zigzag': dict(inner=[(0, 'opacity:0;transform:translate(var(--dx),var(--dy)) scale(.3)'), (.5, 'opacity:1;transform:translateY(-22px)'), (.75, 'transform:translateY(6px)'), (1, ID)], ease='ease-out', st=60, label='ziguezague'),
 'holo': dict(menu=[(0, 'clip-path:inset(0 0 100% 0);filter:hue-rotate(90deg) brightness(1.8)'), (.8, 'clip-path:inset(0 0 0% 0);filter:hue-rotate(0deg) brightness(1.3)'), (1, 'clip-path:inset(0 0 0% 0);filter:hue-rotate(0deg) brightness(1)')], ease='linear', st=0, label='varredura holográfica'),
 'rgb': dict(inner=[(0, 'opacity:0;filter:drop-shadow(12px 0 0 #ff2a6d) drop-shadow(-12px 0 0 #00f0ff)'), (1, 'opacity:1;filter:drop-shadow(0px 0 0 #ff2a6d) drop-shadow(0px 0 0 #00f0ff)')], ease='steps(4,end)', st=40, label='separação RGB'),
 'decrypt': dict(inner=[(0, 'opacity:0'), (.15, 'opacity:1'), (.3, 'opacity:0'), (.45, 'opacity:.8'), (.6, 'opacity:.1'), (.75, 'opacity:1'), (.85, 'opacity:.4'), (1, 'opacity:1')], ease='steps(1,end)', st=70, label='decodifica'),
 'brickstack': dict(inner=[(0, 'opacity:0;transform:translateY(-200px)'), (.7, 'opacity:1;transform:translateY(0)'), (.85, 'transform:translateY(-12px)'), (1, ID)], ease='ease-in', st=120, label='empilha peça por peça'),
 'snap': dict(inner=[(0, 'opacity:0;transform:scale(1.7)'), (.6, 'opacity:1;transform:scale(.9)'), (1, ID)], ease='ease-out', st=50, label='encaixe'),
 'tumble': dict(inner=[(0, 'opacity:0;transform:translateY(-120px) rotate(-200deg)'), (1, ID)], ease='cubic-bezier(.3,1.3,.5,1)', st=60, label='cambalhota'),
 'zoomrects': dict(menu=[(0, 'opacity:0;transform:scale(.1)'), (.01, 'opacity:1;transform:scale(.1)'), (1, ID)], ease='steps(5,end)', st=0, label='zoom de janela'),
 'dither': dict(menu=[(0, 'opacity:0'), (1, 'opacity:1')], ease='steps(4,end)', st=0, label='pontilhado'),
 'disk': dict(menu=[(0, 'opacity:0;transform:translateX(-70px)'), (1, ID)], ease='steps(6,end)', st=0, label='disquete entrando'),
 'softrise': dict(inner=[(0, 'opacity:0;transform:translateY(14px);filter:blur(4px)'), (1, 'opacity:1;transform:none;filter:blur(0px)')], ease='cubic-bezier(.2,.8,.2,1)', st=40, label='sobe e foca'),
 'ringdraw': dict(ring=[(0, 'opacity:0;transform:rotate(-120deg) scale(1.15)'), (1, ID)], inner=[(0, 'opacity:0'), (1, 'opacity:1')], ease='cubic-bezier(.2,.8,.2,1)', st=70, label='o anel gira e assenta'),
 'glowseq': dict(inner=[(0, 'opacity:0;filter:brightness(3)'), (.5, 'opacity:1;filter:brightness(2.2)'), (1, 'opacity:1;filter:brightness(1)')], ease='ease-out', st=90, label='acende em sequência'),
}

# ---------- fechamentos ----------
CLOSE = {
 'shrink': dict(inner=[(1, 'opacity:0;transform:translate(var(--dx),var(--dy)) scale(.2)')], ease='ease-in', st=20, label='volta ao cursor'),
 'fadeout': dict(inner=[(1, 'opacity:0')], ease='ease-in', st=15, label='esmaece'),
 'blurout': dict(menu=[(1, 'opacity:0;transform:scale(.96);filter:blur(8px)')], init='filter:blur(0px)', ease='ease-in', st=0, label='desfoca'),
 'dropout': dict(inner=[(1, 'opacity:0;transform:translateY(60px)')], ease='ease-in', st=30, label='cai'),
 'glitchout': dict(inner=[(.25, 'opacity:.3;transform:translate(-8px,0)'), (.5, 'opacity:1;transform:translate(6px,1px)'), (.75, 'opacity:.2;transform:translate(-3px,0)'), (1, 'opacity:0;transform:translate(12px,0)')], ease='steps(1,end)', st=20, label='falha'),
 'crtoff': dict(menu=[(.5, 'transform:scale(1,.006);filter:brightness(3)'), (.85, 'transform:scale(0,.006);filter:brightness(3)'), (1, 'opacity:0;transform:scale(0,0)')], init='filter:brightness(1)', ease='ease-in', st=0, label='desliga o CRT'),
 'typeout': dict(inner=[(.02, 'opacity:0'), (1, 'opacity:0')], ease='linear', st=60, label='some um por vez'),
 'wipeup': dict(menu=[(1, 'clip-path:inset(0 0 100% 0)')], init='clip-path:inset(0 0 0% 0)', ease='linear', st=0, label='varre para cima'),
 'spinout': dict(outer=[(1, 'opacity:0;transform:rotate(60deg) scale(.6)')], ring=[(1, 'opacity:0;transform:rotate(60deg) scale(.6)')], ease='ease-in', st=0, label='gira para fora'),
 'pixelout': dict(inner=[(1, 'opacity:0;transform:scale(0)')], ease='steps(4,end)', st=30, label='encolhe em pixel'),
 'fallout': dict(inner=[(1, 'opacity:0;transform:translateY(150px) rotate(40deg)')], ease='ease-in', st=40, label='desmorona'),
 'irisclose': dict(menu=[(1, 'clip-path:circle(0px at 170px 158px)')], init='clip-path:circle(260px at 170px 158px)', ease='ease-in', st=0, label='íris fecha'),
 'wipeout': dict(menu=[(1, 'clip-path:inset(0 0 0 100%)')], init='clip-path:inset(0 0% 0 0)', ease='cubic-bezier(.7,0,.2,1)', st=0, label='cortina sai'),
 'popout': dict(inner=[(.4, 'opacity:1;transform:scale(1.25)'), (1, 'opacity:0;transform:scale(1.5)')], ease='ease-out', st=30, label='estoura'),
 'scatter': dict(inner=[(1, 'opacity:0;transform:translate(calc(var(--dx) * -1.2),calc(var(--dy) * -1.2)) rotate(40deg)')], ease='ease-in', st=15, label='espalha'),
 'squashout': dict(inner=[(.4, 'transform:scale(1.2,.8)'), (1, 'opacity:0;transform:scale(.1,1.4)')], ease='ease-in', st=25, label='espreme e some'),
 'slideup': dict(menu=[(1, 'opacity:0;transform:translateY(-30px)')], ease='ease-in', st=0, label='sobe e some'),
 'rot90out': dict(outer=[(1, 'opacity:0;transform:rotate(90deg) scale(.7)')], ease='steps(3,end)', st=0, label='quartos de volta'),
 'axisout': dict(inner=[(1, 'opacity:0;transform:translate(calc(var(--dx) * -1.3),calc(var(--dy) * -1.3))')], ease='ease-in', st=20, label='sai pelos eixos'),
 'rainout': dict(inner=[(1, 'opacity:0;transform:translateY(150px)')], ease='steps(6,end)', st=40, label='escorre'),
 'spriteout': dict(inner=[(.3, 'transform:translateY(-14px)'), (1, 'opacity:0;transform:translateY(160px)')], ease='steps(5,end)', st=40, label='pula e cai'),
 'decryptout': dict(inner=[(.2, 'opacity:.2'), (.4, 'opacity:1'), (.6, 'opacity:0'), (.8, 'opacity:.6'), (1, 'opacity:0')], ease='steps(1,end)', st=30, label='embaralha'),
 'rgbout': dict(inner=[(1, 'opacity:0;filter:drop-shadow(12px 0 0 #ff2a6d) drop-shadow(-12px 0 0 #00f0ff)')], init='filter:drop-shadow(0px 0 0 #ff2a6d) drop-shadow(0px 0 0 #00f0ff)', ease='steps(4,end)', st=20, label='separa e some'),
 'tumbleout': dict(inner=[(1, 'opacity:0;transform:translateY(140px) rotate(160deg)')], ease='ease-in', st=40, label='rola para baixo'),
 'zoomout': dict(menu=[(1, 'opacity:0;transform:scale(.1)')], ease='steps(5,end)', st=0, label='zoom para dentro'),
 'ditherout': dict(menu=[(1, 'opacity:0')], ease='steps(4,end)', st=0, label='pontilha e some'),
 'diskout': dict(menu=[(1, 'opacity:0;transform:translateX(70px)')], ease='steps(6,end)', st=0, label='disquete sai'),
 'fanclose': dict(outer=[(1, 'opacity:0;transform:rotate(70deg)')], ease='ease-in', st=25, label='fecha o leque'),
}

FOCUS = {
 'grow': ('fGrow 1.4s ease-in-out infinite', 'cresce'), 'jelly': ('fJelly 1.1s ease-in-out infinite', 'treme como gelatina'),
 'glow': ('fGlow 1.3s ease-in-out infinite', 'brilho pulsa'), 'lift': ('fLift 1.2s ease-in-out infinite', 'flutua'),
 'blink': ('fBlink .8s steps(1,end) infinite', 'pisca'), 'invert': ('fInvert .9s steps(1,end) infinite', 'inverte'),
 'flicker': ('fFlicker .7s steps(1,end) infinite', 'tremula'), 'tilt': ('fTilt 1.2s ease-in-out infinite', 'balança'),
 'rgbjit': ('fRgb .5s steps(2,end) infinite', 'cores tremem'), 'wiggle': ('fWiggle .5s ease-in-out infinite', 'sacode'),
 'bounce': ('fBounce .6s steps(2,end) infinite', 'quica em pixel'), 'breathe': ('fBreathe 2s ease-in-out infinite', 'respira'),
 'presslp': ('fPress 1s ease-in-out infinite', 'tecla afunda'),
}
SELECT = {
 'press': ([(.35, 'transform:scale(.84)'), (.7, 'transform:scale(1.12)'), (1, 'transform:none')], 'ease-out', 'aperta'),
 'squash': ([(.3, 'transform:scale(1.3,.7)'), (.6, 'transform:scale(.85,1.2)'), (1, 'transform:none')], 'ease-out', 'espreme'),
 'flash': ([(.2, 'filter:brightness(2.6)'), (1, 'filter:brightness(1)')], 'ease-out', 'clarão'),
 'spin360': ([(1, 'transform:rotate(360deg)')], 'cubic-bezier(.3,.7,.3,1)', 'dá uma volta'),
 'invert': ([(.1, 'filter:invert(1)'), (.4, 'filter:invert(0)'), (.6, 'filter:invert(1)'), (1, 'filter:invert(0)')], 'steps(1,end)', 'pisca invertido'),
 'pixelblink': ([(.2, 'opacity:0'), (.4, 'opacity:1'), (.6, 'opacity:0'), (.8, 'opacity:1')], 'steps(1,end)', 'pisca em pixel'),
}
PILLIN = {
 'rise': [(0, 'opacity:0;transform:translateY(18px)'), (1, ID)], 'pop': [(0, 'opacity:0;transform:scale(.4)'), (.7, 'opacity:1;transform:scale(1.08)'), (1, ID)],
 'fade': [(0, 'opacity:0'), (1, 'opacity:1')], 'drop': [(0, 'opacity:0;transform:translateY(-30px)'), (.7, 'opacity:1;transform:translateY(4px)'), (1, ID)],
 'glitch': [(0, 'opacity:0;transform:translateX(12px)'), (.3, 'opacity:1;transform:translateX(-8px)'), (.6, 'opacity:.3;transform:translateX(4px)'), (1, ID)],
 'type': [(0, 'clip-path:inset(0 100% 0 0)'), (1, 'clip-path:inset(0 0% 0 0)')], 'slide': [(0, 'opacity:0;transform:translateX(-40px)'), (1, ID)],
 'squash': [(0, 'opacity:0;transform:scale(.2,.2)'), (.5, 'opacity:1;transform:scale(1.2,.8)'), (.8, 'transform:scale(.95,1.05)'), (1, ID)],
}
PILL_EASE = {'type': 'steps(8,end)', 'glitch': 'steps(1,end)'}

# ---------- loops (com o menu aberto) ----------
def L(kind, t):
    a, b = t['accent'], t.get('bar', t['accent'])
    full = 'position: absolute; inset: 0; pointer-events: none;'
    if kind == 'breathe':
        return f'<div class="l-breathe" style="{at(CX, CY, 150, 150, f"border-radius: 50%; background: radial-gradient(circle, {a}55 0%, transparent 70%)")}"></div>'
    if kind == 'orbit':
        return f'<div class="l-spin" style="{at(CX, CY, 2 * R + 40, 2 * R + 40, "")}"><span style="position: absolute; left: 50%; top: -4px; width: 8px; height: 8px; margin-left: -4px; border-radius: 50%; background: {a}; box-shadow: 0 0 10px {a}"></span></div>'
    if kind == 'ripple':
        return ''.join(f'<div class="l-ripple" style="{at(CX, CY, 2 * R, 2 * R, f"border-radius: 50%; border: 2px solid {a}; animation-delay: {d}s")}"></div>' for d in (0, 1.2))
    if kind == 'sweep':
        return f'<div class="l-spin3" style="{at(CX, CY, 2 * R + 60, 2 * R + 60, f"border-radius: 50%; background: conic-gradient(from 0deg, {a}55 0deg, transparent 50deg, transparent 360deg)")}"></div>'
    if kind == 'bubbles':
        return ''.join(f'<span class="l-bubble" style="position: absolute; left: {x}px; top: 300px; width: {s}px; height: {s}px; border-radius: 50%; border: 2px solid {a}; animation-delay: {d}s"></span>' for x, s, d in [(40, 14, 0), (90, 9, .8), (250, 12, .4), (300, 8, 1.3), (200, 10, 2), (130, 7, 1.6)])
    if kind == 'wobblering':
        return f'<svg class="l-spin8" width="{2 * R + 60}" height="{2 * R + 60}" viewBox="0 0 {2 * R + 60} {2 * R + 60}" style="position: absolute; left: {CX - R - 30}px; top: {CY - R - 30}px" aria-hidden="true"><circle cx="{R + 30}" cy="{R + 30}" r="{R + 24}" fill="none" stroke="{a}" stroke-width="3" stroke-dasharray="3 12" stroke-linecap="round"/></svg>'
    if kind == 'shimmer':
        return f'<svg class="l-spin3" width="{2 * R + 40}" height="{2 * R + 40}" viewBox="0 0 {2 * R + 40} {2 * R + 40}" style="position: absolute; left: {CX - R - 20}px; top: {CY - R - 20}px" aria-hidden="true"><circle cx="{R + 20}" cy="{R + 20}" r="{R}" fill="none" stroke="{a}" stroke-width="2" stroke-dasharray="70 700" stroke-linecap="round"/></svg>'
    if kind == 'scanlines':
        return f'<div class="l-scan" style="{full} background: repeating-linear-gradient(0deg, {a}14 0 1px, transparent 1px 3px)"></div>'
    if kind == 'roll':
        return f'<div class="l-scan" style="{full} background: repeating-linear-gradient(0deg, {a}12 0 1px, transparent 1px 3px)"></div><div class="l-roll" style="position: absolute; left: 0; right: 0; top: 0; height: 40px; background: linear-gradient({a}00, {a}22, {a}00)"></div>'
    if kind == 'rain':
        cols = [(24, '1\n0\n1\n1\n0\nア\n1', 0, 2.4), (300, '0\n1\nカ\n0\n1\n1', .7, 2.0), (56, '1\n1\n0\nサ\n0', 1.4, 2.8), (270, 'タ\n0\n1\n0\n1\n0', .3, 2.2)]
        return ''.join(f'<div class="l-rain" style="position: absolute; left: {x}px; top: 0; font-size: 11px; line-height: 14px; white-space: pre-line; color: {a}; opacity: .5; animation-delay: {d}s; animation-duration: {du}s">{txt}</div>' for x, txt, d, du in cols)
    if kind == 'rotsq':
        return f'<div class="l-spin8" style="{at(CX, CY, 150, 150, "border: 3px solid #141414; opacity: .25")}"></div>'
    if kind == 'axislines':
        return f'<div class="l-slide" style="position: absolute; left: {CX - R - 40}px; top: {CY - 9}px; width: 18px; height: 18px; background: #e63946"></div><div class="l-slidev" style="position: absolute; left: {CX - 9}px; top: {CY - R - 40}px; width: 18px; height: 18px; border-radius: 50%; background: #1d3557"></div>'
    if kind == 'colorblock':
        return ''.join(f'<div class="l-hop" style="position: absolute; left: {x}px; top: {y}px; width: 22px; height: 22px; background: {c}; {r} animation-delay: {d}s"></div>' for x, y, c, r, d in [(20, 20, '#e63946', '', 0), (296, 24, '#f4a300', 'border-radius: 50%;', .5), (24, 286, '#1d3557', 'border-radius: 50% 50% 0 0;', 1)])
    if kind == 'stars':
        pts = [(30, 30), (300, 40), (60, 280), (290, 270), (170, 14), (20, 160), (322, 170), (110, 300)]
        return ''.join(f'<span class="l-twinkle" style="position: absolute; left: {x}px; top: {y}px; width: 4px; height: 4px; background: #ffffff; animation-delay: {k * .25}s"></span>' for k, (x, y) in enumerate(pts))
    if kind == 'marquee':
        return f'<div class="l-blink" style="position: absolute; left: 0; right: 0; top: 10px; text-align: center; font-size: 8px; color: #ff004d">INSERT COIN</div>'
    if kind == 'shapes':
        return '<svg class="l-float" width="40" height="40" viewBox="0 0 40 40" style="position: absolute; left: 290px; top: 30px" aria-hidden="true"><polygon points="20,4 36,34 4,34" fill="#ffc75f" stroke="#1b1b1b" stroke-width="3"/></svg><div class="l-float2" style="position: absolute; left: 22px; top: 230px; width: 26px; height: 26px; border-radius: 50%; border: 4px solid #845ec2"></div><div class="l-float" style="position: absolute; left: 290px; top: 250px; width: 16px; height: 16px; background: #1b1b1b; transform: rotate(30deg)"></div>'
    if kind == 'confetti':
        cs = ['#ff6f91', '#00c2a8', '#ffc75f', '#845ec2']
        return ''.join(f'<span class="l-confetti" style="position: absolute; left: {x}px; top: -10px; width: 6px; height: 10px; background: {cs[k % 4]}; animation-delay: {k * .27:.2f}s"></span>' for k, x in enumerate([20, 60, 110, 150, 200, 240, 280, 320, 90, 180, 260, 40]))
    if kind == 'squiggle':
        return '<div style="position: absolute; left: 20px; top: 286px; width: 300px; height: 20px; overflow: hidden"><svg class="l-squig" width="400" height="20" viewBox="0 0 400 20" aria-hidden="true"><path d="M0 10q10-10 20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0t20 0" fill="none" stroke="#845ec2" stroke-width="4" stroke-linecap="round"/></svg></div>'
    if kind == 'zigzag':
        return '<svg width="300" height="24" viewBox="0 0 300 24" style="position: absolute; left: 20px; top: 286px" aria-hidden="true"><polyline class="l-dash" points="0,20 20,4 40,20 60,4 80,20 100,4 120,20 140,4 160,20 180,4 200,20 220,4 240,20 260,4 280,20 300,4" fill="none" stroke="#ff6f91" stroke-width="4" stroke-dasharray="14 10"/></svg>'
    if kind == 'glitchbars':
        return ''.join(f'<div class="l-gbar" style="position: absolute; left: {x}px; top: {y}px; width: {w}px; height: 3px; background: {c}; animation-delay: {d}s"></div>' for x, y, w, c, d in [(20, 60, 120, '#00f0ff', 0), (200, 120, 110, '#ff2a6d', .3), (60, 240, 160, '#fcee0a', .6), (220, 200, 90, '#00f0ff', .9)])
    if kind == 'rgbsplit':
        return ''.join(f'<svg class="l-jit{k}" width="{CW}" height="330" viewBox="0 0 {CW} 330" style="position: absolute; left: 0; top: 0; mix-blend-mode: screen" aria-hidden="true"><circle cx="{CX}" cy="{CY}" r="{R + 34}" fill="none" stroke="{c}" stroke-width="1.5" stroke-opacity=".7"/></svg>' for k, c in ((1, '#ff2a6d'), (2, '#00f0ff')))
    if kind == 'ticker':
        return '<div style="position: absolute; left: 0; right: 0; top: 300px; height: 16px; overflow: hidden"><div class="l-tick" style="white-space: nowrap; font-size: 11px; color: #00f0ff; letter-spacing: 2px">0x3F A1 7C // DECODE OK // 0x5E 9B 22 // TEXT_AI // 0x3F A1 7C // DECODE OK // 0x5E 9B 22 // TEXT_AI //</div></div>'
    if kind == 'studs':
        return f'<div style="{at(CX, CY, 2 * R + 78, 2 * R + 78, "border-radius: 50%; overflow: hidden")}"><div class="l-shine" style="position: absolute; top: -20%; bottom: -20%; width: 40px; background: linear-gradient(90deg, transparent, rgba(255,255,255,0.35), transparent); transform: skewX(-20deg)"></div></div>'
    if kind == 'floatbrick':
        return '<div class="l-float" style="position: absolute; left: 292px; top: 26px; width: 30px; height: 18px; border-radius: 3px; background: #237841; box-shadow: inset 0 -4px 0 rgba(0,0,0,0.25)"></div><div class="l-float2" style="position: absolute; left: 18px; top: 270px; width: 30px; height: 18px; border-radius: 3px; background: #d01012; box-shadow: inset 0 -4px 0 rgba(0,0,0,0.25)"></div>'
    if kind == 'ditherpat':
        return f'<div class="l-dither" style="{full} background: repeating-conic-gradient(#2b2a26 0 25%, transparent 0 50%) 0 0 / 4px 4px"></div>'
    if kind == 'led':
        return '<div style="position: absolute; left: 270px; top: 296px; width: 58px; height: 14px; border-radius: 3px; background: #c9c1ab; box-shadow: inset 0 2px 0 #b4ab94"></div><span class="l-blink" style="position: absolute; left: 252px; top: 299px; width: 8px; height: 8px; border-radius: 50%; background: #f08a24; box-shadow: 0 0 6px #f08a24"></span>'
    if kind == 'twinkle':
        return ''.join(f'<span class="l-twinkle" style="{at(*pos(k + .5, R + 26), 4, 4, f"border-radius: 50%; background: {a}; animation-delay: {k * .2:.1f}s")}"></span>' for k in range(8))
    if kind in ('caret', 'none'):
        return ''
    raise KeyError(kind)

LOOP_LABEL = {'breathe': 'halo respira', 'orbit': 'ponto orbita o anel', 'ripple': 'ondas no anel', 'sweep': 'radar varre', 'bubbles': 'bolhas sobem',
 'wobblering': 'anel pontilhado gira', 'shimmer': 'luz corre no anel', 'scanlines': 'linhas de varredura', 'roll': 'faixa de luz desce',
 'rain': 'chuva de caracteres', 'rotsq': 'quadrado gira', 'axislines': 'formas correm nos eixos', 'colorblock': 'blocos de cor saltam',
 'stars': 'estrelas piscam', 'marquee': 'INSERT COIN pisca', 'shapes': 'formas flutuam', 'confetti': 'confete cai', 'squiggle': 'rabisco corre',
 'zigzag': 'ziguezague anda', 'glitchbars': 'barras de falha', 'rgbsplit': 'anel treme em RGB', 'ticker': 'dados correm', 'studs': 'brilho passa na base',
 'floatbrick': 'peças flutuam', 'ditherpat': 'pontilhado tremula', 'led': 'luz do drive pisca', 'twinkle': 'pontos cintilam', 'caret': 'cursor pisca'}

COMMON = '''
@keyframes fGrow{0%,100%{transform:scale(1.04)}50%{transform:scale(1.1)}}
@keyframes fJelly{0%,100%{transform:scale(1,1)}25%{transform:scale(1.12,.9)}50%{transform:scale(.94,1.08)}75%{transform:scale(1.04,.97)}}
@keyframes fGlow{0%,100%{filter:drop-shadow(0 0 0 var(--acc))}50%{filter:drop-shadow(0 0 10px var(--acc))}}
@keyframes fLift{0%,100%{transform:translateY(-1px)}50%{transform:translateY(-5px)}}
@keyframes fBlink{0%{opacity:1}50%{opacity:.35}}
@keyframes fInvert{0%{filter:invert(0)}50%{filter:invert(1)}}
@keyframes fFlicker{0%{opacity:1}20%{opacity:.4}40%{opacity:1}70%{opacity:.75}}
@keyframes fTilt{0%,100%{transform:rotate(-6deg)}50%{transform:rotate(6deg)}}
@keyframes fRgb{0%{filter:drop-shadow(2px 0 0 #ff2a6d) drop-shadow(-2px 0 0 #00f0ff)}50%{filter:drop-shadow(-2px 0 0 #ff2a6d) drop-shadow(2px 0 0 #00f0ff)}}
@keyframes fWiggle{0%,100%{transform:rotate(-8deg)}50%{transform:rotate(8deg)}}
@keyframes fBounce{0%{transform:none}50%{transform:translateY(-6px)}}
@keyframes fBreathe{0%,100%{transform:scale(1);opacity:1}50%{transform:scale(1.06);opacity:.85}}
@keyframes fPress{0%,100%{transform:none}50%{transform:translateY(3px)}}
.l-breathe{animation:lBreathe 2.4s ease-in-out infinite}
@keyframes lBreathe{0%,100%{transform:scale(.9);opacity:.45}50%{transform:scale(1.15);opacity:.95}}
.l-spin{animation:lSpin 4s linear infinite}.l-spin3{animation:lSpin 3s linear infinite}.l-spin8{animation:lSpin 8s linear infinite}
@keyframes lSpin{to{transform:rotate(360deg)}}
.l-ripple{animation:lRipple 2.4s ease-out infinite both}
@keyframes lRipple{0%{transform:scale(.4);opacity:.8}100%{transform:scale(1.35);opacity:0}}
.l-bubble{animation:lBubble 2.8s ease-in infinite both}
@keyframes lBubble{0%{transform:none;opacity:0}15%{opacity:1}100%{transform:translateY(-280px);opacity:0}}
.l-scan{animation:lScan .4s steps(3,end) infinite}
@keyframes lScan{to{background-position:0 3px}}
.l-roll{animation:lRoll 3s linear infinite}
@keyframes lRoll{0%{transform:translateY(-40px)}100%{transform:translateY(330px)}}
.l-rain{animation:lRain 2.4s steps(10,end) infinite both}
@keyframes lRain{0%{transform:translateY(-100px);opacity:0}10%{opacity:.6}100%{transform:translateY(330px);opacity:0}}
.l-slide{animation:lSlide 2.6s ease-in-out infinite alternate}.l-slidev{animation:lSlideV 3.2s ease-in-out infinite alternate}
@keyframes lSlide{to{transform:translateX(272px)}}@keyframes lSlideV{to{transform:translateY(272px)}}
.l-hop{animation:lHop 1.5s steps(1,end) infinite}
@keyframes lHop{0%{transform:none}50%{transform:rotate(90deg) scale(1.3)}}
.l-twinkle{animation:lTw 1.6s steps(2,end) infinite}
@keyframes lTw{0%{opacity:1}50%{opacity:.1}}
.l-blink,.lp-caret .caret{animation:lBlink 1s steps(1,end) infinite}
@keyframes lBlink{0%{opacity:1}50%{opacity:0}}
.l-float{animation:lFloat 2.2s ease-in-out infinite}.l-float2{animation:lFloat 2.8s ease-in-out .6s infinite}
@keyframes lFloat{0%,100%{transform:translateY(0) rotate(0)}50%{transform:translateY(-10px) rotate(12deg)}}
.l-confetti{animation:lConf 2.6s linear infinite both}
@keyframes lConf{0%{transform:translate(0,0) rotate(0);opacity:0}10%{opacity:1}100%{transform:translate(30px,330px) rotate(540deg);opacity:0}}
.l-squig{animation:lSquig 1s linear infinite}
@keyframes lSquig{to{transform:translateX(-40px)}}
.l-dash{animation:lDash 1s linear infinite}
@keyframes lDash{to{stroke-dashoffset:-24}}
.l-gbar{animation:lGbar 1.2s steps(1,end) infinite both}
@keyframes lGbar{0%{opacity:0}10%{opacity:1;transform:translateX(-6px)}20%{opacity:0}55%{opacity:1;transform:translateX(8px)}60%{opacity:0}}
.l-jit1{animation:lJit .35s steps(2,end) infinite}.l-jit2{animation:lJit .35s steps(2,end) .17s infinite reverse}
@keyframes lJit{0%{transform:translate(2px,0)}50%{transform:translate(-3px,1px)}}
.l-tick{animation:lTick 6s linear infinite}
@keyframes lTick{to{transform:translateX(-50%)}}
.l-shine{animation:lShine 2.6s ease-in-out infinite}
@keyframes lShine{0%{left:-60px}60%,100%{left:110%}}
.l-dither{animation:lDither .9s steps(1,end) infinite}
@keyframes lDither{0%{opacity:.04}33%{opacity:.09}66%{opacity:.02}}
.bar{animation:pBar .8s ease-in-out infinite;transform-origin:center}
@keyframes pBar{0%,100%{transform:scaleY(.3)}50%{transform:scaleY(1)}}
.blk{animation:pBar .9s steps(3,end) infinite;transform-origin:bottom}
.dotb{animation:pDot 1s ease-in-out infinite}
@keyframes pDot{0%,100%{transform:none}40%{transform:translateY(-6px)}}
@keyframes cur{0%,17%{opacity:0;transform:none}18%{opacity:1;transform:none}28%{transform:translate(var(--hx),var(--hy))}52%{transform:translate(var(--hx),var(--hy)) scale(1)}53%{transform:translate(var(--hx),var(--hy)) scale(.8)}55%{transform:translate(var(--hx),var(--hy)) scale(1)}64%{opacity:1;transform:translate(var(--hx),var(--hy))}66%,100%{opacity:0;transform:translate(var(--hx),var(--hy))}}
.cur{animation:cur 6.4s cubic-bezier(.4,0,.2,1) infinite both}
@keyframes gMenu{0%,1.9%{visibility:hidden}2%,88%{visibility:visible}88.1%,100%{visibility:hidden}}
@keyframes gLoop{0%,15.9%{opacity:0}16%,61.9%{opacity:1}62%,100%{opacity:0}}
@keyframes gFoc{0%,27.9%{opacity:0;transform:scale(.85)}29%{opacity:1;transform:scale(1.08)}31%{opacity:1;transform:none}60.9%{opacity:1;transform:none}61%,100%{opacity:0;transform:none}}
@keyframes burst{0%,51.9%{opacity:0;transform:scale(.5)}52%{opacity:1;transform:scale(.5)}60%,100%{opacity:0;transform:scale(2.2)}}
.gm{animation:gMenu 6.4s linear infinite}.gl{animation:gLoop 6.4s linear infinite}.gf{animation:gFoc 6.4s ease-out infinite both}
.burst{animation:burst 6.4s ease-out infinite both}
@media (prefers-reduced-motion: reduce){*{animation:none !important}}
'''

def frames(fr, a, b, ease):
    """Converte quadros locais (t de 0 a 1) em percentuais do ciclo, entre a e b."""
    out = []
    for k, (t, css) in enumerate(fr):
        pct = a + t * (b - a)
        tf = f';animation-timing-function:{ease}' if k < len(fr) - 1 else ''
        out.append((pct, css + tf))
    return out

def kf(name, op_, cl_, target, openease, closeease):
    """Keyframes de um alvo: estado inicial, abertura, repouso, fechamento, escondido."""
    o = op_.get(target)
    c = cl_.get(target)
    if not o and not c:
        return None
    if not o:
        o = [(0, 'opacity:0'), (1, 'opacity:1')]
    idle = o[-1][1]
    init = cl_.get('init', '') if c else ''
    if not c:
        c = [(1, 'opacity:0')]
    rows = [(0, o[0][1])]
    rows += frames(o, *O, openease)
    rows.append((C[0], idle + (';' + init if init else '') + f';animation-timing-function:{closeease}'))
    rows += frames(c, *C, closeease)[0:]
    rows.append((100, c[-1][1]))
    # A partir do segundo quadro do fechamento, o tempo já vem certo; o último leva ao 100%.
    body = ''.join(f'{p:.2f}%{{{css}}}' for p, css in rows)
    return f'@keyframes {name}{{{body}}}'

def variant_css(pre, v, t):
    o, c = OPEN[v['open']], CLOSE[v['close']]
    css = []
    for target in ('menu', 'ring', 'outer', 'inner'):
        k = kf(f'{pre}{target}', o, c, target, o['ease'], c['ease'])
        if k:
            css.append(k)
            css.append(f'.{pre}{target}{{animation:{pre}{target} {P} linear infinite both}}')
    # anel e centro sem quadros próprios: esmaecem
    if 'ring' not in o and 'ring' not in c:
        css.append(f'@keyframes {pre}ring{{0%,{O[0]}%{{opacity:0}}{O[0] + 6}%{{opacity:1}}{C[0]}%{{opacity:1}}{C[1]}%,100%{{opacity:0}}}}.{pre}ring{{animation:{pre}ring {P} linear infinite both}}')
    css.append(f'@keyframes {pre}cen{{0%,{O[0] + 4}%{{opacity:0;transform:scale(.85)}}{O[1]}%{{opacity:1;transform:none}}{C[0]}%{{opacity:1;transform:none}}{C[1] - 3}%,100%{{opacity:0;transform:scale(.9)}}}}.{pre}cen{{animation:{pre}cen {P} ease-out infinite both}}')
    sf, se, _ = SELECT[v['select']]
    sel_rows = [(0, 'transform:none;filter:brightness(1) invert(0);opacity:1'), (SEL[0], 'transform:none;filter:brightness(1) invert(0);opacity:1;animation-timing-function:' + se)]
    sel_rows += frames(sf, *SEL, se)
    sel_rows.append((100, 'transform:none;filter:brightness(1) invert(0);opacity:1'))
    css.append(f'@keyframes {pre}sel{{' + ''.join(f'{p:.2f}%{{{s}}}' for p, s in sel_rows) + f'}}.{pre}sel{{animation:{pre}sel {P} linear infinite both}}')
    pin = PILLIN[v['pill']]
    pe = PILL_EASE.get(v['pill'], 'ease-out')
    pr = [(0, pin[0][1]), (PIL[0], pin[0][1] + ';animation-timing-function:' + pe)] + frames(pin, PIL[0], PIL[0] + 5, pe)
    pr += [(PIL[1] - 3, pin[-1][1]), (PIL[1], 'opacity:0'), (100, 'opacity:0')]
    css.append(f'@keyframes {pre}pill{{' + ''.join(f'{p:.2f}%{{{s}}}' for p, s in pr) + f'}}.{pre}pill{{animation:{pre}pill {P} linear infinite both}}')
    css.append(f'.{pre}foc{{animation:{FOCUS[v["focus"]][0]}}}')
    return '\n'.join(css)

def stagger(v, i):
    o = OPEN[v['open']]
    if o.get('dist'):
        return min(i, 8 - i) * o['st']
    return i * o['st']

CURSOR = '<svg width="20" height="20" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 2l15 9-7 1.5L8.5 20z" fill="#ffffff" stroke="#111111" stroke-width="1.6" stroke-linejoin="round"/></svg>'

def bars(kind, c):
    if kind == 'blocks':
        return ''.join(f'<span class="blk" style="width: 5px; height: 14px; background: {c}; display: inline-block; animation-delay: -{k * 130 % 900}ms"></span>' for k in range(7))
    if kind == 'dots':
        return ''.join(f'<span class="dotb" style="width: 7px; height: 7px; border-radius: 50%; background: {c}; display: inline-block; animation-delay: {k * 150}ms"></span>' for k in range(3))
    if kind == 'wave':
        return ''.join(f'<span class="bar" style="width: 2px; height: {h}px; border-radius: 1px; background: {c}; display: inline-block; animation-delay: -{k * 97 % 800}ms"></span>' for k, h in enumerate((5, 9, 14, 18, 12, 7, 16, 10, 6, 13, 8, 15, 5)))
    return ''.join(f'<span class="bar" style="width: 3px; height: {h}px; border-radius: 2px; background: {c}; display: inline-block; animation-delay: -{h * 53 % 700}ms"></span>' for h in (6, 12, 18, 10, 14, 7, 16, 11, 8))

def cell(t, v, idx):
    pre = f'v{idx}'
    hx, hy = pos(HOT, R - 18)
    items = []
    for i in range(8):
        x, y = pos(i)
        d = stagger(v, i)
        items.append(f'<div class="{pre}outer" style="position: absolute; inset: 0; transform-origin: {CX}px {CY}px; animation-delay: {d}ms"><div class="{pre}inner" style="position: absolute; inset: 0; transform-origin: {x:.0f}px {y:.0f}px; --dx: {CX - x:.0f}px; --dy: {CY - y:.0f}px; animation-delay: {d}ms">{item_html(t, i, False)}</div></div>')
    x, y = pos(HOT)
    hot = (f'<div class="gf" style="position: absolute; inset: 0; transform-origin: {x:.0f}px {y:.0f}px"><div class="{pre}foc" style="position: absolute; inset: 0; transform-origin: {x:.0f}px {y:.0f}px">'
           f'<div class="{pre}sel" style="position: absolute; inset: 0; transform-origin: {x:.0f}px {y:.0f}px">{item_html(t, HOT, True)}</div></div></div>')
    burst = f'<div class="burst" style="{at(x, y, 64, 64, f"border-radius: 50%; border: 3px solid {t["accent"]}")}"></div>' if v.get('burst') else ''
    loop = L(v['loop'], t)
    cls = ' lp-caret' if v['loop'] == 'caret' else ''
    pill = (f'<div class="{pre}pill" style="position: absolute; left: 0; right: 0; top: 292px; display: flex; justify-content: center">'
            f'<div style="display: flex; align-items: center; gap: 4px; min-height: 18px; {t["pill"]}">{bars(v["bars"], t["bar"])}</div></div>')
    o, c = OPEN[v['open']], CLOSE[v['close']]
    lab = (f'<div style="padding: 12px 4px 0; font-family: Inter, sans-serif; color: #e9e9ee">'
           f'<div style="font-size: 14px; font-weight: 600">{"ABCD"[idx]} · {v["name"]}{" <span style=\"font-weight: 400; color: #9a9aa3\">(do canvas)</span>" if idx == 0 else ""}</div>'
           f'<div style="font-size: 11.5px; line-height: 1.5; color: #a8a8b3; margin-top: 4px">Abre: {o["label"]} · Foco: {FOCUS[v["focus"]][1]} · Seleção: {SELECT[v["select"]][2]}{" + onda" if v.get("burst") else ""}<br>Fecha: {c["label"]} · Loop: {LOOP_LABEL[v["loop"]]} · Pílula: {v["pill"]}/{v["bars"]}</div></div>')
    return (f'<div style="width: {CW}px; flex: none">'
            f'<div class="{cls.strip()}" style="position: relative; width: {CW}px; height: 330px; overflow: hidden; border-radius: 14px; background: {t["bg"]}; color: {t["text"]}; font-family: {t["ff"].replace(chr(34), "&quot;")}; --acc: {t["accent"]}">'
            f'<div class="gm" style="position: absolute; inset: 0"><div class="{pre}menu" style="position: absolute; inset: 0; transform-origin: {CX}px {CY}px">'
            f'<div class="gl" style="position: absolute; inset: 0">{loop}</div>'
            f'<div class="{pre}ring" style="position: absolute; inset: 0; transform-origin: {CX}px {CY}px">{t["ring"]}</div>'
            f'{"".join(items)}{hot}{burst}'
            f'<div class="{pre}cen" style="position: absolute; inset: 0; transform-origin: {CX}px {CY}px">{t["center"]}</div>'
            f'</div></div>'
            f'<div class="cur" style="position: absolute; left: {CX}px; top: {CY}px; z-index: 5; --hx: {hx - CX:.0f}px; --hy: {hy - CY:.0f}px">{CURSOR}</div>'
            f'{pill}</div>{lab}</div>')

V = {
 'toolbox': [
  dict(name='Pop do cursor', open='pop', close='shrink', focus='grow', select='press', loop='breathe', pill='rise', bars='bars'),
  dict(name='Leque', open='fan', close='fanclose', focus='lift', select='press', burst=True, loop='orbit', pill='pop', bars='bars'),
  dict(name='Ondulação', open='ripple', close='fadeout', focus='glow', select='flash', burst=True, loop='ripple', pill='rise', bars='dots'),
  dict(name='Foco suave', open='spotlight', close='blurout', focus='breathe', select='flash', loop='sweep', pill='fade', bars='wave')],
 'jellykit': [
  dict(name='Elástico', open='elastic', close='shrink', focus='jelly', select='squash', loop='bubbles', pill='pop', bars='bars'),
  dict(name='Gelatina', open='squash', close='squashout', focus='jelly', select='squash', loop='wobblering', pill='squash', bars='bars'),
  dict(name='Bolhas', open='bubble', close='popout', focus='lift', select='press', burst=True, loop='bubbles', pill='rise', bars='dots'),
  dict(name='Gota', open='drip', close='irisclose', focus='glow', select='press', loop='breathe', pill='drop', bars='wave')],
 'comando': [
  dict(name='Esmaecer', open='fade', close='fadeout', focus='glow', select='press', loop='caret', pill='fade', bars='bars'),
  dict(name='Janela que desce', open='slidedown', close='slideup', focus='lift', select='flash', loop='shimmer', pill='rise', bars='bars'),
  dict(name='Holofote', open='spotlight', close='blurout', focus='glow', select='press', loop='breathe', pill='fade', bars='dots'),
  dict(name='Teclas', open='keycap', close='fadeout', focus='presslp', select='press', loop='caret', pill='pop', bars='bars')],
 'fosforo': [
  dict(name='Digitação', open='type', close='typeout', focus='blink', select='flash', loop='scanlines', pill='type', bars='blocks'),
  dict(name='Ligar o CRT', open='crt', close='crtoff', focus='flicker', select='flash', loop='roll', pill='type', bars='blocks'),
  dict(name='Varredura', open='scan', close='wipeup', focus='blink', select='invert', loop='scanlines', pill='type', bars='blocks'),
  dict(name='Chuva', open='rain', close='rainout', focus='flicker', select='flash', loop='rain', pill='type', bars='blocks')],
 'bauhaus': [
  dict(name='Giro', open='spin', close='spinout', focus='grow', select='press', loop='rotsq', pill='slide', bars='bars'),
  dict(name='Eixos', open='axis', close='axisout', focus='tilt', select='press', burst=True, loop='axislines', pill='slide', bars='bars'),
  dict(name='Quarto de volta', open='rot90', close='rot90out', focus='grow', select='spin360', loop='rotsq', pill='pop', bars='blocks'),
  dict(name='Cortina de cor', open='wipe', close='wipeout', focus='lift', select='press', loop='colorblock', pill='slide', bars='bars')],
 'pixel': [
  dict(name='Digitação 8-bit', open='type', close='pixelout', focus='blink', select='pixelblink', loop='stars', pill='type', bars='blocks'),
  dict(name='Cresce em pixel', open='pixelgrow', close='pixelout', focus='bounce', select='pixelblink', burst=True, loop='scanlines', pill='pop', bars='blocks'),
  dict(name='Insert coin', open='coin', close='typeout', focus='blink', select='flash', loop='marquee', pill='type', bars='blocks'),
  dict(name='Sprites caindo', open='sprite', close='spriteout', focus='bounce', select='squash', loop='stars', pill='drop', bars='blocks')],
 'memphis': [
  dict(name='Elástico', open='elastic', close='shrink', focus='wiggle', select='squash', loop='shapes', pill='pop', bars='bars'),
  dict(name='Confete', open='confetti', close='scatter', focus='jelly', select='squash', burst=True, loop='confetti', pill='pop', bars='dots'),
  dict(name='Rabisco', open='wiggle', close='spinout', focus='tilt', select='press', loop='squiggle', pill='rise', bars='bars'),
  dict(name='Ziguezague', open='zigzag', close='dropout', focus='lift', select='squash', loop='zigzag', pill='drop', bars='bars')],
 'cyberpunk': [
  dict(name='Falha', open='glitch', close='glitchout', focus='rgbjit', select='flash', loop='glitchbars', pill='glitch', bars='wave'),
  dict(name='Varredura holográfica', open='holo', close='wipeup', focus='glow', select='flash', burst=True, loop='roll', pill='glitch', bars='wave'),
  dict(name='Separação RGB', open='rgb', close='rgbout', focus='rgbjit', select='flash', loop='rgbsplit', pill='glitch', bars='bars'),
  dict(name='Decodificar', open='decrypt', close='decryptout', focus='flicker', select='invert', loop='ticker', pill='type', bars='blocks')],
 'blocos': [
  dict(name='Queda', open='drop', close='dropout', focus='lift', select='press', loop='studs', pill='drop', bars='bars'),
  dict(name='Empilhar', open='brickstack', close='fallout', focus='bounce', select='squash', loop='floatbrick', pill='drop', bars='blocks'),
  dict(name='Encaixe', open='snap', close='popout', focus='presslp', select='press', burst=True, loop='studs', pill='pop', bars='bars'),
  dict(name='Cambalhota', open='tumble', close='tumbleout', focus='tilt', select='spin360', loop='floatbrick', pill='drop', bars='bars')],
 'bege': [
  dict(name='Digitação', open='type', close='typeout', focus='invert', select='invert', loop='caret', pill='type', bars='blocks'),
  dict(name='Zoom de janela', open='zoomrects', close='zoomout', focus='invert', select='flash', loop='led', pill='pop', bars='blocks'),
  dict(name='Pontilhado', open='dither', close='ditherout', focus='blink', select='invert', loop='ditherpat', pill='fade', bars='blocks'),
  dict(name='Disquete', open='disk', close='diskout', focus='lift', select='press', loop='led', pill='slide', bars='blocks')],
 'noturno': [
  dict(name='Esmaecer', open='fade', close='fadeout', focus='glow', select='press', loop='breathe', pill='fade', bars='bars'),
  dict(name='Subida suave', open='softrise', close='blurout', focus='lift', select='flash', loop='orbit', pill='rise', bars='bars'),
  dict(name='Anel que assenta', open='ringdraw', close='fadeout', focus='glow', select='press', burst=True, loop='shimmer', pill='fade', bars='wave'),
  dict(name='Acende em sequência', open='glowseq', close='fadeout', focus='breathe', select='press', burst=True, loop='twinkle', pill='fade', bars='dots')],
}

BW = 28 * 2 + 4 * CW + 3 * 20
BH = 28 + 52 + 330 + 96 + 20

def board(t):
    vs = V[t['key']]
    css = COMMON + '\n'.join(variant_css(f'v{k}', v, t) for k, v in enumerate(vs))
    fonts = f'<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family={t["gfont"]}&amp;display=swap">'
    cells = ''.join(cell(t, v, k) for k, v in enumerate(vs))
    return f'''<!doctype html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<title>Animações · {t["name"]}</title>
<script src="./support.js"></script>
</head>
<body>
<x-dc>
<helmet>
{fonts}
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;600&amp;display=swap">
<style>
body{{margin:0}}
a{{color:#9a9aa3}}a:hover{{color:#ffffff}}
{css}
</style>
</helmet>
<div style="width: {BW}px; height: {BH}px; box-sizing: border-box; padding: 28px; background: #1a1a1f; font-family: Inter, sans-serif">
<div style="display: flex; align-items: baseline; gap: 14px; height: 52px">
<h2 style="margin: 0; font-size: 24px; font-weight: 600; color: #ffffff">{t["name"]}</h2>
<span style="font-size: 13px; color: #a8a8b3">Cada quadro repete: abre → foco → seleciona → fecha → pílula do ditado. Escolha uma letra.</span>
</div>
<div style="display: flex; gap: 20px">{cells}</div>
</div>
</x-dc>
<script type="text/x-dc" data-dc-script data-props='{{"$preview":{{"width":{BW},"height":{BH}}}}}'>
class Component extends DCLogic {{
renderVals() {{ return {{}}; }}
}}
</script>
</body>
</html>
'''

if __name__ == '__main__':
    import os
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'root', 'project')
    for t in T:
        s = board(t)
        open(os.path.join(root, f'Anim-{t["key"]}.dc.html'), 'w').write(s)
        print(t['key'], len(s))
