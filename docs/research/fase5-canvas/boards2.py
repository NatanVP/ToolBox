"""Quadros de ícones (11 temas × 13 ações) e da fusão de temas ao entrar numa gaveta."""
import os
from icons import NOMES, ICON_CSS, icon_anim_css
from themes import T, BYKEY, CW, CX, CY, R, HOT, pos, at, item_html, flexc
from anim import CURSOR

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'root', 'project')
ACOES = ['ditado', 'copiar', 'colar', 'excluir', 'historico', 'ia', 'tela', 'regiao', 'ocr', 'contagotas', 'apps', 'config', 'gaveta']
PIXEL = {'fosforo', 'pixel', 'bege'}

def head(title, fonts):
    links = ''.join(f'<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family={f}&amp;display=swap">\n' for f in fonts)
    return f'''<!doctype html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<title>{title}</title>
<script src="./support.js"></script>
</head>
<body>
<x-dc>
<helmet>
{links}'''

def tail(w, h):
    return f'''</x-dc>
<script type="text/x-dc" data-dc-script data-props='{{"$preview":{{"width":{w},"height":{h}}}}}'>
class Component extends DCLogic {{
renderVals() {{ return {{}}; }}
}}
</script>
</body>
</html>
'''

def icons_board():
    COLW, NAMEW, ROWH = 88, 200, 92
    W = 56 + NAMEW + COLW * len(ACOES)
    H = 56 + 70 + 40 + ROWH * len(T)
    css = [ICON_CSS, 'body{margin:0}', 'a{color:#9a9aa3}a:hover{color:#ffffff}',
           '.tile{transition:transform .15s}.tile:hover{transform:translateY(-3px)}']
    rows = []
    for r, t in enumerate(T):
        cells = []
        for c, n in enumerate(ACOES):
            filt = f'filter: {t["icon_filter"]};' if 'icon_filter' in t else ''
            tbg = f'background: {t["tile_bg"]}; border-radius: 10px;' if 'tile_bg' in t else ''
            cells.append(f'<div class="tile c{c}" style="width: {COLW}px; flex: none; display: flex; justify-content: center"><div style="width: 58px; height: 58px; {flexc(tbg + filt)}">{t["big_icon"](n)}</div></div>')
        rows.append(f'<div class="{"pxr" if t["key"] in PIXEL else "np"}" style="display: flex; align-items: center; height: {ROWH - 8}px; margin-bottom: 8px; border-radius: 12px; background: {t["bg"]}; font-family: {t["ff"].replace(chr(34), "&quot;")}">'
                    f'<div style="width: {NAMEW}px; flex: none; padding-left: 18px; box-sizing: border-box; color: {t["text"]}; font-size: {9 if t["key"] == "pixel" else 15}px; font-weight: 600; line-height: 1.4">{t["name"]}</div>{"".join(cells)}</div>')
    for c in range(len(ACOES)):
        d = f'{c * 0.18:.2f}s'
        css.append(icon_anim_css(f'.np .c{c}', dur='2.4s', delay=d, it='infinite'))
        css.append(icon_anim_css(f'.pxr .c{c}', dur='2.4s', delay=d, it='infinite', pixel_mode=True))
    header = ''.join(f'<div style="width: {COLW}px; flex: none; text-align: center; font-size: 11.5px; color: #a8a8b3; line-height: 1.3">{NOMES[n]}</div>' for n in ACOES)
    fonts = sorted({t['gfont'] for t in T} | {'Inter:wght@400;600'})
    body = (f'<style>\n' + '\n'.join(css) + '\n</style>\n</helmet>\n'
            f'<div style="width: {W}px; height: {H}px; box-sizing: border-box; padding: 28px; background: #1a1a1f; font-family: Inter, sans-serif">'
            f'<div style="height: 70px"><h2 style="margin: 0; font-size: 24px; font-weight: 600; color: #ffffff">Ícones por tema</h2>'
            f'<p style="margin: 6px 0 0; font-size: 13px; color: #a8a8b3">Cada ícone repete o ciclo curto que fará ao ganhar foco. Passe o mouse para ver o item subir.</p></div>'
            f'<div style="display: flex; height: 40px; align-items: center"><div style="width: {NAMEW}px; flex: none"></div>{header}</div>'
            f'{"".join(rows)}</div>\n')
    return head('Ícones por tema', fonts) + body + tail(W, H), W, H

def fusion_board():
    A, B = BYKEY['jellykit'], BYKEY['cyberpunk']
    S = 1.5
    W, H = 1000, 600
    hx, hy = pos(HOT, R - 18)
    x, y = pos(HOT)
    css = '''body{margin:0}
a{color:#9a9aa3}a:hover{color:#ffffff}
@keyframes zA{0%{opacity:0;transform:scale(.6)}4%{opacity:1;transform:none;filter:blur(0px)}22%{opacity:1;transform:none;filter:blur(0px)}26%{opacity:0;transform:scale(.85);filter:blur(6px)}62%{opacity:0;transform:scale(.85);filter:blur(6px)}66%{opacity:1;transform:none;filter:blur(0px)}90%{opacity:1;transform:none}95%,100%{opacity:0;transform:scale(.6)}}
@keyframes zB{0%,22%{opacity:0;transform:scale(1.12);filter:blur(6px)}26%{opacity:1;transform:none;filter:blur(0px)}62%{opacity:1;transform:none;filter:blur(0px)}66%,100%{opacity:0;transform:scale(1.12);filter:blur(6px)}}
@keyframes zBg{0%,22%{opacity:0}26%,62%{opacity:1}66%,100%{opacity:0}}
@keyframes zFoc{0%,13.9%{opacity:0}15%,22%{opacity:1}23%,100%{opacity:0}}
@keyframes zCur{0%,6%{opacity:0;transform:none}8%{opacity:1;transform:none}15%{transform:translate(var(--hx),var(--hy))}19%{transform:translate(var(--hx),var(--hy)) scale(1)}20%{transform:translate(var(--hx),var(--hy)) scale(.8)}21%{transform:translate(var(--hx),var(--hy)) scale(1)}50%{transform:translate(var(--hx),var(--hy))}56%{transform:none}59%{transform:scale(1)}60%{transform:scale(.8)}61%{transform:scale(1)}72%{opacity:1;transform:none}74%,100%{opacity:0;transform:none}}
@keyframes zPill{0%,35%{opacity:0;transform:translateY(16px)}39%,54%{opacity:1;transform:none}57%,100%{opacity:0;transform:translateY(16px)}}
@keyframes s1{0%,21%{opacity:1}23%,100%{opacity:.32}}
@keyframes s2{0%,21%{opacity:.32}23%,31%{opacity:1}33%,100%{opacity:.32}}
@keyframes s3{0%,31%{opacity:.32}33%,60%{opacity:1}62%,100%{opacity:.32}}
@keyframes s4{0%,60%{opacity:.32}62%,96%{opacity:1}98%,100%{opacity:.32}}
.zA{animation:zA 9s cubic-bezier(.3,.7,.3,1) infinite both}.zB{animation:zB 9s cubic-bezier(.3,.7,.3,1) infinite both}
.zBg{animation:zBg 9s linear infinite both}.zFoc{animation:zFoc 9s linear infinite both}
.zCur{animation:zCur 9s cubic-bezier(.4,0,.2,1) infinite both}.zPill{animation:zPill 9s ease-out infinite both}
.s1{animation:s1 9s linear infinite both}.s2{animation:s2 9s linear infinite both}.s3{animation:s3 9s linear infinite both}.s4{animation:s4 9s linear infinite both}
.bar{animation:pBar .8s ease-in-out infinite;transform-origin:center}
@keyframes pBar{0%,100%{transform:scaleY(.3)}50%{transform:scaleY(1)}}
@media (prefers-reduced-motion: reduce){*{animation:none !important}}
'''
    itemsA = ''.join(item_html(A, i, False) for i in range(8))
    itemsB = ''.join(item_html(B, i, False) for i in range(8))
    lab = f'<div style="{at(x + 30, y - 40, 76, 22, flexc("background: #2a1830; color: #ffffff; border-radius: 999px; font-size: 11px; font-weight: 700"))}">Ditado 2</div>'
    backB = f'<div style="{at(CX, CY, 110, 44, flexc("clip-path: polygon(8px 0, 100% 0, 100% calc(100% - 8px), calc(100% - 8px) 100%, 0 100%, 0 8px); background: #fcee0a; color: #0a0a0f; font-weight: 700; font-size: 12px; letter-spacing: 1px"))}">&lt;&lt; VOLTAR</div>'
    bars = ''.join(f'<span class="bar" style="width: 2px; height: {h}px; background: #fcee0a; display: inline-block; animation-delay: -{k * 97 % 800}ms"></span>' for k, h in enumerate((5, 9, 14, 18, 12, 7, 16, 10, 6, 13)))
    stage = (f'<div style="position: relative; width: {CW}px; height: 330px; transform: scale({S}); transform-origin: 0 0">'
             f'<div style="position: absolute; inset: 0; background: {A["bg"]}; border-radius: 10px"></div>'
             f'<div class="zBg" style="position: absolute; inset: 0; background: {B["bg"]}; border-radius: 10px"></div>'
             f'<div class="zA" style="position: absolute; inset: 0; transform-origin: {CX}px {CY}px; color: {A["text"]}; font-family: &quot;DM Sans&quot;, sans-serif">{A["ring"]}{itemsA}'
             f'<div class="zFoc" style="position: absolute; inset: 0">{item_html(A, HOT, True)}</div>{A["center"]}{lab}</div>'
             f'<div class="zB" style="position: absolute; inset: 0; transform-origin: {CX}px {CY}px; color: {B["text"]}; font-family: Rajdhani, sans-serif">{B["ring"]}{itemsB}{backB}</div>'
             f'<div class="zPill" style="position: absolute; left: 0; right: 0; top: 292px; display: flex; justify-content: center"><div style="display: flex; gap: 3px; align-items: center; min-height: 18px; color: #fcee0a; font-family: Rajdhani, sans-serif; {B["pill"]}">{bars}</div></div>'
             f'<div class="zCur" style="position: absolute; left: {CX}px; top: {CY}px; z-index: 5; --hx: {hx - CX:.0f}px; --hy: {hy - CY:.0f}px">{CURSOR}</div></div>')
    steps = [('s1', 'Raiz no seu tema', 'O menu principal está em Jellykit, o tema que você escolheu.'),
             ('s2', 'Entra na gaveta “Ditado 2”', 'As cores se fundem e as formas antigas se dissolvem enquanto as novas aparecem, em ~300 ms.'),
             ('s3', 'Dentro dela, HUD cyberpunk', 'Vale para a gaveta, para as subgavetas dela e para a pílula do ditado que você abrir ali.'),
             ('s4', 'Voltar', 'A mesma fusão leva de volta ao Jellykit do menu principal.')]
    st = ''.join(f'<li class="{c}" style="margin-bottom: 18px"><div style="font-size: 16px; font-weight: 600; color: #ffffff">{n}</div><div style="font-size: 13px; line-height: 1.5; color: #b4b4be; margin-top: 4px">{d}</div></li>' for c, n, d in steps)
    body = (f'<style>\n{css}</style>\n</helmet>\n'
            f'<div style="width: {W}px; height: {H}px; box-sizing: border-box; padding: 28px; background: #1a1a1f; font-family: Inter, sans-serif; display: flex; gap: 36px">'
            f'<div style="width: {int(CW * S)}px; height: {int(330 * S)}px; flex: none; border-radius: 14px; overflow: hidden">{stage}</div>'
            f'<div style="flex: 1; min-width: 0"><h2 style="margin: 0 0 6px; font-size: 24px; font-weight: 600; color: #ffffff">Tema por gaveta</h2>'
            f'<p style="margin: 0 0 22px; font-size: 13px; color: #a8a8b3; line-height: 1.5">O destaque acompanha o passo que está passando na animação.</p>'
            f'<ol style="list-style: none; margin: 0; padding: 0">{st}</ol>'
            f'<p style="margin: 8px 0 0; font-size: 12.5px; color: #8e8e98; line-height: 1.5">Quem vence: gaveta, depois botão do mouse, depois o tema geral. Um item com destaque próprio muda só a cor, a forma, o ícone e o foco dele, por cima do tema da gaveta.</p></div>'
            f'</div>\n')
    return head('Tema por gaveta', ['DM+Sans:wght@400;700', 'Rajdhani:wght@500;700', 'Inter:wght@400;600']) + body + tail(W, H), W, H

if __name__ == '__main__':
    s, w, h = icons_board()
    open(os.path.join(ROOT, 'Icones.dc.html'), 'w').write(s)
    print('icones', len(s), w, h)
    s, w, h = fusion_board()
    open(os.path.join(ROOT, 'Fusao.dc.html'), 'w').write(s)
    print('fusao', len(s), w, h)
