"""Os 11 temas, em versão de quadro pequeno (célula de 340 px), para as animações, os ícones e a fusão."""
import math
from icons import stroke, pixel

CW, CX, CY, R = 340, 170, 158, 106
HOT = 1
ITEMS = ['ditado', 'gaveta', 'historico', 'ia', 'regiao', 'ocr', 'contagotas', 'apps']
SHORT = ['Ditado', 'Editar', 'Histórico', 'Texto IA', 'Região', 'OCR', 'Conta-gotas', 'Apps']

def pos(i, r=R, cx=CX, cy=CY):
    a = math.radians(i * 45)
    return cx + r * math.sin(a), cy - r * math.cos(a)

def at(x, y, w, h, extra=''):
    return f'position: absolute; left: {x - w / 2:.0f}px; top: {y - h / 2:.0f}px; width: {w}px; height: {h}px; box-sizing: border-box; {extra}'

def svg(inner, w=CW, h=330):
    return f'<svg width="{w}" height="{h}" viewBox="0 0 {w} {h}" style="position: absolute; left: 0; top: 0; overflow: visible" aria-hidden="true">{inner}</svg>'

def ring(r, c, w=1, extra=''):
    return f'<circle cx="{CX}" cy="{CY}" r="{r}" fill="none" stroke="{c}" stroke-width="{w}" {extra}/>'

def flexc(extra):
    return 'display: flex; align-items: center; justify-content: center; ' + extra

T = []

def theme(**k):
    T.append(k)

# ToolBox (padrão atual)
theme(key='toolbox', name='ToolBox (padrão)', gfont='Inter:wght@400;600', ff='Inter, sans-serif',
      bg='#161b24', text='#e8edf5', accent='#1e72b7', muted='#8a94a6', surface='#131823', border='rgba(255,255,255,0.12)',
      size=48,
      item=lambda i, hot: 'border-radius: 50%; ' + ('background: #1e72b7; border: 1px solid #60acf0;' if hot else 'background: #1b2231; border: 1px solid rgba(255,255,255,0.12);'),
      icon=lambda n, hot: stroke(n, '#ffffff' if hot else '#c9d3e3', 22, 1.8),
      ring=svg(ring(R, 'rgba(19,24,35,0.92)', 70)),
      center=f'<div style="{at(CX, CY, 74, 74, flexc("border-radius: 50%; background: #131823; border: 1px solid rgba(255,255,255,0.12); font-size: 11px; font-weight: 600; text-align: center; line-height: 1.2"))}">Texto<br>com IA</div>',
      pill='background: #131823; border: 1px solid rgba(255,255,255,0.14); border-radius: 999px; padding: 8px 14px;', bar='#60acf0',
      big_icon=lambda n: stroke(n, '#c9d3e3', 30, 1.8))

# Jellykit
blob = ['48% 52% 45% 55% / 55% 45% 55% 45%', '55% 45% 52% 48% / 45% 55% 48% 52%']
theme(key='jellykit', name='Jellykit', gfont='DM+Sans:wght@400;700&family=DM+Mono:wght@500', ff='"DM Sans", sans-serif',
      bg='#fff6fa', text='#2a1830', accent='#ff8fc7', muted='#a7809a', surface='#ffffff', border='#f3cfe0', size=52,
      item=lambda i, hot: f'border-radius: {blob[i % 2]}; ' + ('border: 2px solid #2a1830; background: #ff8fc7; box-shadow: 0 5px 0 #2a1830;' if hot else 'border: 2px solid #f3cfe0; background: #ffffff; box-shadow: 0 5px 0 #f6d7e6;'),
      icon=lambda n, hot: stroke(n, '#2a1830' if hot else '#7a4a68', 22, 2, fill='rgba(255,255,255,0.6)' if hot else '#ffe3f1'),
      ring=svg(ring(R, '#f4c6dd', 2, 'stroke-dasharray="2 8" stroke-linecap="round"')),
      center=f'<div style="{at(CX, CY, 96, 78, flexc("border-radius: 46% 54% 50% 50% / 52% 48% 52% 48%; background: #ffffff; border: 2px solid #2a1830; font-size: 12px; font-weight: 700; text-align: center"))}">Texto com IA</div>',
      pill='background: #2a1830; color: #ffffff; border-radius: 999px; padding: 8px 16px;', bar='#ff8fc7',
      big_icon=lambda n: stroke(n, '#7a4a68', 30, 2, fill='#ffe3f1'))

# Paleta de comandos
theme(key='comando', name='Paleta de comandos', gfont='Inter:wght@400;600&family=JetBrains+Mono:wght@500', ff='Inter, sans-serif',
      bg='#0b0b0c', text='#ededed', accent='#ff6363', muted='#8e8e93', surface='#161618', border='#2a2a2e', size=54,
      item=lambda i, hot: 'border-radius: 12px; ' + ('background: #1f1f23; border: 1px solid #ff6363; box-shadow: 0 0 0 4px rgba(255,99,99,0.15);' if hot else 'background: #161618; border: 1px solid #2a2a2e;'),
      icon=lambda n, hot: stroke(n, '#ff6363' if hot else '#a1a1a6', 22, 1.6),
      badge=lambda i: f'<span style="position: absolute; right: -8px; top: -8px; width: 16px; height: 16px; border-radius: 4px; background: #2a2a2e; font-family: &quot;JetBrains Mono&quot;, monospace; font-size: 9px; color: #c7c7cc; {flexc("")}">{i + 1}</span>',
      ring=svg(ring(R, '#232326', 1)),
      center=f'<div style="{at(CX, CY, 132, 44, "border-radius: 10px; background: #161618; border: 1px solid #2a2a2e; display: flex; align-items: center; justify-content: space-between; padding: 0 10px; font-size: 12px; font-weight: 600")}"><span>Texto com IA</span><span style="font-family: &quot;JetBrains Mono&quot;, monospace; font-size: 10px; color: #8e8e93">↵</span></div>',
      pill='background: #161618; border: 1px solid #2a2a2e; border-radius: 10px; padding: 8px 12px;', bar='#ff6363',
      big_icon=lambda n: stroke(n, '#a1a1a6', 30, 1.6))

# Terminal de fósforo
G = '#3dff7a'
theme(key='fosforo', name='Terminal de fósforo', gfont='IBM+Plex+Mono:wght@400;600', ff='"IBM Plex Mono", monospace',
      bg='#050a06', text=G, accent=G, muted='rgba(61,255,122,0.6)', surface='#050a06', border=G, size=0,
      text_item=lambda i, hot: (f'[{i + 1}] {SHORT[i].lower()}', 'font-size: 11px; padding: 0 4px; white-space: nowrap; ' + (f'background: {G}; color: #050a06;' if hot else f'color: {G};')),
      ring=svg(ring(R, G, 1, 'stroke-opacity="0.35" stroke-dasharray="1 6"')),
      center=f'<div style="{at(CX, CY, 124, 56, "border: 1px solid #3dff7a; display: flex; flex-direction: column; justify-content: center; padding: 0 8px; font-size: 10px; gap: 2px")}"><div>&gt; texto_ia<span class="caret" style="background: #3dff7a">&#160;</span></div><div style="opacity: 0.6">corrigir|traduzir</div></div>',
      pill=f'border: 1px solid {G}; padding: 6px 12px;', bar=G,
      big_icon=lambda n: pixel(n, G, 30, 14, 2.2), icon_filter='drop-shadow(0 0 3px rgba(61,255,122,0.8))')

# Bauhaus
bh = ['#e63946', '#1d3557', '#f4a300', '#1d3557', '#e63946', '#f4a300', '#1d3557', '#e63946']
shp = ['border-radius: 50%;', 'border-radius: 0;', 'border-radius: 50% 50% 0 0;', 'border-radius: 0 50% 50% 0;']
theme(key='bauhaus', name='Bauhaus', gfont='Jost:wght@500;700', ff='Jost, sans-serif',
      bg='#f1ece2', text='#141414', accent='#f4a300', muted='#1d3557', surface='#f1ece2', border='#141414', size=50,
      item=lambda i, hot: shp[i % 4] + (f' background: #141414; border: 4px solid {bh[i]}; transform: scale(1.18);' if hot else f' background: {bh[i]}; border: none;'),
      icon=lambda n, hot: stroke(n, '#ffffff', 22, 2.6, cap='square'),
      ring=svg(f'<rect x="{CX - R - 40}" y="{CY - 2}" width="{2 * R + 80}" height="4" fill="#141414"/><rect x="{CX - 2}" y="{CY - R - 40}" width="4" height="{2 * R + 80}" fill="#141414"/>'),
      center=f'<div style="{at(CX, CY, 84, 84, flexc("border-radius: 50%; background: #f4a300; font-weight: 700; font-size: 12px; text-align: center; line-height: 1.05; text-transform: uppercase"))}">Texto<br>com IA</div>',
      pill='background: #1d3557; color: #f1ece2; padding: 8px 16px; letter-spacing: 2px; font-weight: 700;', bar='#e63946',
      big_icon=lambda n: stroke(n, '#141414', 30, 2.6, cap='square'))

# Arcade 8-bit
theme(key='pixel', name='Arcade 8-bit', gfont='Press+Start+2P', ff='"Press Start 2P", monospace',
      bg='#10101a', text='#ffffff', accent='#ffcc00', muted='#5a5a8a', surface='#2d2d4a', border='#5a5a8a', size=48,
      item=lambda i, hot: 'border-radius: 0; border: none; ' + ('background: #ffcc00; box-shadow: 0 0 0 4px #ff004d, 6px 6px 0 #000;' if hot else 'background: #2d2d4a; box-shadow: 0 0 0 4px #5a5a8a;'),
      icon=lambda n, hot: pixel(n, '#10101a' if hot else '#c2c3f0', 26, 16, 2.2),
      ring=svg(''.join(f'<rect x="{CX + R * math.sin(math.radians(k * 12)) - 3:.0f}" y="{CY - R * math.cos(math.radians(k * 12)) - 3:.0f}" width="6" height="6" fill="#2d2d4a"/>' for k in range(30))),
      center=f'<div style="{at(CX, CY, 112, 50, "background: #000; border: 3px solid #ffffff; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 6px; font-size: 7px")}"><div>TEXTO IA</div><div class="caret" style="color: #ffcc00">▶ START</div></div>',
      pill='background: #000; border: 3px solid #ffcc00; padding: 8px 12px; color: #ffcc00; font-size: 8px;', bar='#ffcc00',
      big_icon=lambda n: pixel(n, '#c2c3f0', 32, 16, 2.2, shadow='#000000'))

# Memphis
mp = ['#ff6f91', '#00c2a8', '#ffc75f', '#845ec2', '#ff6f91', '#00c2a8', '#ffc75f', '#845ec2']
theme(key='memphis', name='Memphis anos 80', gfont='Rubik:wght@500;800', ff='Rubik, sans-serif',
      bg='#fff4e0', text='#1b1b1b', accent='#00c2a8', muted='#1b1b1b', surface='#ffffff', border='#1b1b1b', size=50,
      item=lambda i, hot: f'border-radius: {"50%" if i % 2 else "12px"}; border: 3px solid #1b1b1b; ' + (f'background: #1b1b1b; box-shadow: 5px 5px 0 {mp[i]};' if hot else f'background: {mp[i]};'),
      icon=lambda n, hot: stroke(n, '#ffc75f' if hot else '#1b1b1b', 22, 2.4),
      ring=svg('<path d="M20 40q14-20 28 0t28 0t28 0" fill="none" stroke="#845ec2" stroke-width="4" stroke-linecap="round"/><polygon points="300,250 324,290 276,290" fill="#ffc75f" stroke="#1b1b1b" stroke-width="3"/><circle cx="40" cy="280" r="14" fill="none" stroke="#ff6f91" stroke-width="4"/>'),
      center=f'<div style="{at(CX, CY, 96, 56, flexc("background: #ffffff; border: 3px solid #1b1b1b; border-radius: 30px; font-weight: 800; font-size: 12px; transform: rotate(-4deg)"))}">Texto IA!</div>',
      pill='background: #00c2a8; border: 3px solid #1b1b1b; border-radius: 999px; padding: 7px 16px; font-weight: 800;', bar='#1b1b1b',
      big_icon=lambda n: stroke(n, '#1b1b1b', 30, 2.4), icon_filter='drop-shadow(2px 2px 0 #ff6f91)')

# HUD cyberpunk
Y = '#fcee0a'
cut = 'clip-path: polygon(8px 0, 100% 0, 100% calc(100% - 8px), calc(100% - 8px) 100%, 0 100%, 0 8px);'
theme(key='cyberpunk', name='HUD cyberpunk', gfont='Rajdhani:wght@500;700', ff='Rajdhani, sans-serif',
      bg='#0a0a0f', text=Y, accent=Y, muted='#6a6a80', surface='#1a1a22', border='#00f0ff', size=50,
      item=lambda i, hot: cut + (f' background: {Y};' if hot else ' background: #1a1a22;'),
      icon=lambda n, hot: stroke(n, '#0a0a0f' if hot else '#00f0ff', 22, 1.6, cap='square'),
      ring=svg(ring(R + 34, Y, 1, 'stroke-dasharray="40 8 4 8"') + ring(R - 34, '#00f0ff', 1, 'stroke-dasharray="2 6"') + '<text x="12" y="20" font-family="Rajdhani" font-size="10" fill="#00f0ff">SYS://TOOLBOX · LINK OK</text>'),
      center=f'<div style="{at(CX, CY, 110, 44, flexc(cut + " background: #fcee0a; color: #0a0a0f; font-weight: 700; font-size: 13px; letter-spacing: 1px"))}">TEXTO_IA &gt;&gt;</div>',
      pill='background: #1a1a22; border-left: 4px solid #ff2a6d; padding: 7px 12px; letter-spacing: 2px; font-weight: 700;', bar=Y,
      big_icon=lambda n: stroke(n, '#00f0ff', 30, 1.6, cap='square'), icon_filter='drop-shadow(1.5px 0 0 #ff2a6d)')

# Blocos de montar
bl = ['#d01012', '#0055bf', '#f2cd37', '#237841', '#d01012', '#0055bf', '#f2cd37', '#237841']
def studs(c):
    return ''.join(f'<span style="position: absolute; top: -7px; left: {l}px; width: 13px; height: 7px; border-radius: 3px 3px 0 0; background: {c}; box-shadow: inset 0 -2px 0 rgba(0,0,0,0.2)"></span>' for l in (8, 29))
theme(key='blocos', name='Blocos de montar', gfont='Titan+One&family=Nunito:wght@800', ff='Nunito, sans-serif',
      bg='#e8e3d5', text='#1b1b1b', accent='#f2cd37', muted='#5c5c5c', surface='#8b8b8b', border='#ffffff', size=50,
      item=lambda i, hot: f'border-radius: 4px; background: {bl[i]}; ' + ('border: 3px solid #ffffff; box-shadow: inset 0 -5px 0 rgba(0,0,0,0.25), 0 7px 0 rgba(0,0,0,0.3); transform: translateY(-5px);' if hot else 'border: none; box-shadow: inset 0 -5px 0 rgba(0,0,0,0.25);'),
      icon=lambda n, hot: stroke(n, '#ffffff', 22, 2.8),
      extra=lambda i: studs(bl[i]),
      ring=f'<div style="{at(CX, CY, 2 * R + 78, 2 * R + 78, "border-radius: 50%; background: #8b8b8b; box-shadow: inset 0 -7px 0 rgba(0,0,0,0.2)")}"></div>',
      center=f'<div style="{at(CX, CY, 90, 54, flexc("background: #f2cd37; border-radius: 6px; box-shadow: inset 0 -5px 0 rgba(0,0,0,0.2); font-family: &quot;Titan One&quot;, cursive; font-size: 13px"))}">Texto IA</div>',
      pill='background: #ffffff; border-radius: 6px; padding: 8px 14px; font-weight: 800; box-shadow: inset 0 -4px 0 rgba(0,0,0,0.12);', bar='#d01012',
      big_icon=lambda n: stroke(n, '#ffffff', 30, 3.0), icon_filter='drop-shadow(0 2px 0 rgba(0,0,0,0.35))', tile_bg='#0055bf')

# Retrocomputação bege
theme(key='bege', name='Retrocomputação bege', gfont='VT323&family=IBM+Plex+Sans:wght@600', ff='"IBM Plex Sans", sans-serif',
      bg='#d9d2c0', text='#2b2a26', accent='#f08a24', muted='#6b6656', surface='#e9e3d3', border='#b4ab94', size=50,
      item=lambda i, hot: 'border-radius: 4px; ' + ('background: #f08a24; border: 2px solid #9a5512; box-shadow: 0 1px 0 #9a5512; transform: translateY(3px);' if hot else 'background: #f3efe4; border: 2px solid #b4ab94; box-shadow: 0 4px 0 #b4ab94;'),
      icon=lambda n, hot: pixel(n, '#2b2a26', 24, 20, 1.9),
      ring=f'<div style="{at(CX, CY, 2 * R + 78, 2 * R + 78, "border-radius: 20px; background: #e9e3d3; border: 2px solid #b4ab94; box-shadow: inset 0 -5px 0 #c9c1ab")}"></div>',
      center=f'<div style="{at(CX, CY, 112, 58, flexc("background: #1e2a1e; border: 5px solid #b4ab94; border-radius: 8px; font-family: VT323, monospace; font-size: 17px; color: #9cff9c"))}">TEXTO C/ IA<span class="caret">_</span></div>',
      pill='background: #1e2a1e; color: #9cff9c; border: 3px solid #b4ab94; padding: 4px 12px; font-family: VT323, monospace; font-size: 17px;', bar='#9cff9c',
      big_icon=lambda n: pixel(n, '#2b2a26', 30, 20, 1.9))

# Minimal noturno
theme(key='noturno', name='Minimal noturno', gfont='Inter:wght@400;500', ff='Inter, sans-serif',
      bg='#08090a', text='#f7f8f8', accent='#5e6ad2', muted='#62666d', surface='#141516', border='#23252a', size=40,
      item=lambda i, hot: 'border-radius: 10px; ' + ('background: #1c1d20; border: 1px solid #2c2d31;' if hot else 'background: transparent; border: 1px solid transparent;'),
      icon=lambda n, hot: stroke(n, '#f7f8f8' if hot else '#62666d', 19, 1.5),
      ring=svg(ring(R, '#1f2023', 1)),
      center=f'<div style="{at(CX, CY, 110, 40, "display: flex; flex-direction: column; align-items: center; justify-content: center; font-size: 12px; font-weight: 500")}">Texto com IA<div style="font-size: 10px; color: #62666d; font-weight: 400">4 ações</div></div>',
      pill='background: #141516; border: 1px solid #23252a; border-radius: 8px; padding: 7px 10px; color: #8a8f98;', bar='#5e6ad2',
      big_icon=lambda n: stroke(n, '#8a8f98', 30, 1.5))

BYKEY = {t['key']: t for t in T}

def item_html(t, i, hot, cx=CX, cy=CY, r=R):
    """HTML de um item do tema, posicionado no círculo."""
    x, y = pos(i, r, cx, cy)
    if 'text_item' in t:
        txt, css = t['text_item'](i, hot)
        return f'<div style="{at(x, y, 104, 20, flexc(css))}">{txt}</div>'
    s = t['size']
    inner = t['icon'](ITEMS[i], hot) + (t['badge'](i) if 'badge' in t else '') + (t['extra'](i) if 'extra' in t else '')
    return f'<div style="{at(x, y, s, s, flexc(t["item"](i, hot)))}">{inner}</div>'
