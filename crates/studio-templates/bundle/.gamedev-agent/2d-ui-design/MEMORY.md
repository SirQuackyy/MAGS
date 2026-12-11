# 2D Art & UI MEMORY

## .uss design tokens
- (example) `--color-primary: #2E4057; --color-accent: #EDAE49; --color-danger: #D1495B; --color-text: #F4F1DE;`
- (example) `--font-header` (geometric sans bold), `--font-body` (humanist sans); spacing scale 4/8/16/24/32 px.

## HUD safe-zone margins
- (example) 5 % of screen width/height on all edges; 21:9 keeps HUD within the central 16:9 region.

## Z-index / sort-order layer conventions
- (example) PanelSettings sort order: 0 world-space, 10 HUD, 20 menus, 30 modal dialogs, 40 toasts, 100 debug.

## Sprite TextureImporter presets
- (example) UI sprites: Sprite (2D and UI), no mipmaps, Bilinear, Compression High Quality, Alpha Is Transparency on.
