# victory-low-end v2: i7-4790 + RX 7600 8 GB, Windows 10

**English** below, **Português** depois.

## Measured (16/12/2026, one PC, one session)

Gameplay, including driving and a helicopter; log lines every 5 s with more than 3,000 draws (777 lines).

| | |
|---|---|
| Rendered frame, median | 54 ms (about 18 rendered frames a second) |
| Rendered frame, 90th percentile | 65 ms |
| On screen, MVFG frame generation 3x | about 50 to 60 |

Controls answer at the rendered rate. Internal 960x540 on a 1080p TV. An older fork of ours measured
about 9 rendered frames a second on the same PC, but it was another port, with other settings and
another route, so the comparison is rough.

Settings: `LARP_FRAME_GENERATION=3x`, `LARP_FRAME_GENERATOR=mvfg`, `LARP_UPSCALER_SCALE=performance`,
`LARP_FRAME_RATE=20`, `LARP_FRAME_REFRESHES=3` (60 Hz screen); in settings.ini `lod_scale = 0.75`,
`small_cull_threshold = 1`, `texture_detail = 2 levels down`.

## Medido (16/12/2026, um PC, uma sessão)

Jogando, inclusive dirigindo e de helicóptero: uns 18 quadros reais por segundo (quadro mediano de
54 ms, 90% até 65 ms) e 50 a 60 na tela com geração de quadros 3x. O controle responde no ritmo dos
quadros reais. Um fork nosso anterior fazia uns 9 reais no mesmo PC, mas era outro port, com outros
ajustes e outro trajeto: a comparação é aproximada.

## What is not here / O que não está aqui

No game files, and no replacement shaders (`shaders/replace/` of the upstream port is left out).
Nenhum arquivo do jogo e nenhum shader substituto. Not affiliated with the game's developer or publisher.

## Credits (the code underneath)

Based on larp-amd (itself from the VIctory projects) with patches from port-gellhorn and others. GPL-3.0, see LICENSE.
