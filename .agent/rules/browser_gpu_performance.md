# Browser UI & GPU Performance Rules for Embedded / Integrated Graphics

When authoring or modifying web frontends, interactive graphs, or explorer UIs in this workspace:

1. **Forbid Expensive CSS Filters on Animated or Large Elements:**
   - NEVER use `backdrop-filter: blur(...)` or `filter: drop-shadow(...)` on nodes or SVG paths in high-element graphs.
   - On integrated GPUs (Intel HD / AMD Vega APU), CSS filters trigger CPU-based software rasterization, saturating compositor threads (`dwm.exe` on Windows).

2. **Forbid Continuous SVG Keyframe Animations:**
   - Do NOT use `@keyframes` modifying `stroke-dashoffset` or filter properties continuously across many SVG elements.

3. **No Layout Thrashing in Pointer/Wheel Loops:**
   - Never call `getBoundingClientRect()`, `offsetWidth`, or `scrollTop` inside `mousemove`, `touchmove`, or `pan` event loops.
   - Cache viewport dimensions on window resize and reuse the cached rect during pan operations.

4. **Edge Virtualization Invariant:**
   - SVG edges must be virtualized alongside nodes. Do not render edges whose source and target are both outside the expanded viewport buffer.
