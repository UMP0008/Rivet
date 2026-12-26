# Rivet Companion Asset Pack

Transparent layered PNG assets for Rivet's desktop companion (`crates/pet`).

## Layer Structure
All layers use a `512×512` logical coordinate space (except cropped eye/expression layers placed via `rig.json`), with transparent backgrounds and no embedded UI chrome:

- `back_hair.png` (`512×512`) — Outer flowing hair wisps behind the shoulders, animated with independent idle breeze and music-reactive sway.
- `body.png` (`512×512`) — Seated character silhouette, Rivet streetwear jacket, and base face with clean sclera sockets for live cursor tracking.
- `iris_left.png`, `iris_right.png` (`32×32`) — Violet anime irises translated smoothly inside clipped eye sockets to follow the global cursor.
- `expr_blink_half.png`, `expr_blink_closed.png` (`92×78`) — Mid-blink and closed-eye overlays for natural 3-stage blinking.
- `expr_happy.png`, `expr_curious.png`, `expr_sleepy.png`, `expr_vibing.png` (`92×78`) — Mood-specific facial expression overlays composited in face-local space.
- `rig.json` — Normalized anchor points, eye socket clip ellipses, cursor travel clamps, and overlay bounding rect.

## Runtime Overrides
Default assets are embedded into `rivet-shell` at compile time. To test custom layers or outfits without rebuilding, place any subset of the files above in:

```text
$XDG_DATA_HOME/rivet/companion/rivet/   # defaults to ~/.local/share/rivet/companion/rivet/
```

Any file present in the override directory replaces its embedded counterpart on the next `rivet-shell` launch.
