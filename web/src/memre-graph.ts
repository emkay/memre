import { LitElement, css, html, nothing, type PropertyValues } from 'lit'
import {
  forceCenter,
  forceCollide,
  forceLink,
  forceManyBody,
  forceSimulation,
  type Simulation,
  type SimulationLinkDatum,
  type SimulationNodeDatum,
} from 'd3-force'
import type { Edge, GraphNode, GraphView } from './api.ts'

interface SimNode extends SimulationNodeDatum {
  id: string
  note: GraphNode
  /** Radius in world units. */
  r: number
}

interface SimLink extends SimulationLinkDatum<SimNode> {
  source: SimNode
  target: SimNode
  edge: Edge
}

/** Theme tokens resolved to concrete colours (canvas can't read `var()` or `light-dark()`). */
interface Palette {
  text: string
  muted: string
  primary: string
  background: string
}

const MIN_ZOOM = 0.2
const MAX_ZOOM = 6
/** Above this zoom every label is drawn, not just the highlighted ones. */
const LABEL_ZOOM = 1.6
const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)')

/**
 * Force-directed view of the similarity graph.
 *
 * Nodes are notes (size by number of connections); edges are similarity
 * (thickness and opacity by score). Hover for details, click to open, drag a
 * node to move it, drag the background to pan, wheel or +/- to zoom.
 *
 * @fires memre-open - `detail.id` is the note to open.
 */
export class MemreGraph extends LitElement {
  static properties = {
    data: { attribute: false },
    focusId: { type: String, attribute: 'focus-id' },
    hover: { state: true },
  }

  declare data: GraphView | null
  /** Id of the note to highlight and centre on. */
  declare focusId: string
  declare hover: { node: SimNode; x: number; y: number } | null

  private canvas?: HTMLCanvasElement
  private ctx?: CanvasRenderingContext2D
  private sim?: Simulation<SimNode, SimLink>
  private nodes: SimNode[] = []
  private links: SimLink[] = []
  private byId = new Map<string, SimNode>()
  private adjacent = new Map<string, Map<string, Edge>>()
  /** Pan (screen px from centre) and zoom. */
  private view = { x: 0, y: 0, k: 1 }
  private size = { w: 0, h: 0, dpr: 1 }
  private palette: Palette = { text: '#000', muted: '#666', primary: '#a33', background: '#fff' }
  private pointer: { id: number; node?: SimNode; sx: number; sy: number; vx: number; vy: number; moved: boolean } | null = null
  private frame = 0
  private resizeObserver = new ResizeObserver(() => this.resize())
  private themeObserver = new MutationObserver(() => this.readPalette())
  private schemeQuery = window.matchMedia('(prefers-color-scheme: dark)')

  constructor () {
    super()
    this.data = null
    this.focusId = ''
    this.hover = null
  }

  connectedCallback () {
    super.connectedCallback()
    this.resizeObserver.observe(this)
    this.themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'class', 'style'] })
    this.schemeQuery.addEventListener('change', this.readPalette)
  }

  disconnectedCallback () {
    super.disconnectedCallback()
    this.resizeObserver.disconnect()
    this.themeObserver.disconnect()
    this.schemeQuery.removeEventListener('change', this.readPalette)
    this.sim?.stop()
    cancelAnimationFrame(this.frame)
  }

  firstUpdated () {
    this.canvas = this.renderRoot.querySelector('canvas')!
    this.ctx = this.canvas.getContext('2d')!
    // Non-passive so the page doesn't scroll while zooming.
    this.canvas.addEventListener('wheel', this.onWheel, { passive: false })
    this.readPalette()
    this.resize()
  }

  updated (changed: PropertyValues<this>) {
    if (changed.has('data')) this.rebuild()
    if (changed.has('focusId')) {
      // A hover left over from before navigation would hide the new focus.
      this.hover = null
      if (this.focusId) {
        this.view.k = Math.max(this.view.k, 1.3)
        this.centreOn(this.focusId)
      }
      this.requestDraw()
    }
  }

  // ---- data -------------------------------------------------------------

  private rebuild () {
    const data = this.data ?? { nodes: [], edges: [] }
    const old = this.byId
    const firstLayout = old.size === 0
    this.byId = new Map()
    this.nodes = data.nodes.map(note => {
      // Keep positions across live reloads so the graph doesn't jump.
      const prev = old.get(note.id)
      const node: SimNode = { id: note.id, note, r: 4 + 2.2 * Math.sqrt(note.degree), x: prev?.x, y: prev?.y, vx: prev?.vx, vy: prev?.vy }
      this.byId.set(note.id, node)
      return node
    })
    this.adjacent = new Map()
    this.links = []
    for (const edge of data.edges) {
      const source = this.byId.get(edge.source)
      const target = this.byId.get(edge.target)
      if (!source || !target) continue
      this.links.push({ source, target, edge })
      for (const [a, b] of [[edge.source, edge.target], [edge.target, edge.source]]) {
        if (!this.adjacent.has(a)) this.adjacent.set(a, new Map())
        this.adjacent.get(a)!.set(b, edge)
      }
    }

    this.sim?.stop()
    this.sim = forceSimulation<SimNode, SimLink>(this.nodes)
      .force(
        'link',
        forceLink<SimNode, SimLink>(this.links)
          .distance(l => 30 + 90 * (1 - l.edge.score))
          .strength(l => 0.2 + 0.8 * l.edge.score),
      )
      .force('charge', forceManyBody<SimNode>().strength(-90).distanceMax(400))
      .force('center', forceCenter(0, 0))
      .force('collide', forceCollide<SimNode>(n => n.r + 3))
      .on('tick', () => this.requestDraw())
      .stop()

    if (firstLayout || reducedMotion.matches) {
      // Settle off-screen, then frame it, so the first paint isn't a jumble.
      this.sim.alpha(1)
      for (let i = 0; i < 300 && this.sim.alpha() > this.sim.alphaMin(); i++) this.sim.tick()
      this.fit()
      if (this.focusId) this.centreOn(this.focusId)
      this.requestDraw()
    } else {
      this.sim.alpha(0.3).restart()
    }
  }

  // ---- view -------------------------------------------------------------

  private resize () {
    if (!this.canvas) return
    const rect = this.getBoundingClientRect()
    const dpr = window.devicePixelRatio || 1
    this.size = { w: rect.width, h: rect.height, dpr }
    this.canvas.width = Math.round(rect.width * dpr)
    this.canvas.height = Math.round(rect.height * dpr)
    this.requestDraw()
  }

  /** Zoom and pan so every node is visible. */
  fit () {
    if (!this.nodes.length || !this.size.w) return
    let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity]
    for (const n of this.nodes) {
      x0 = Math.min(x0, n.x! - n.r)
      y0 = Math.min(y0, n.y! - n.r)
      x1 = Math.max(x1, n.x! + n.r)
      y1 = Math.max(y1, n.y! + n.r)
    }
    const pad = 40
    const k = clamp(Math.min((this.size.w - pad * 2) / (x1 - x0 || 1), (this.size.h - pad * 2) / (y1 - y0 || 1)), MIN_ZOOM, 2)
    this.view = { k, x: -((x0 + x1) / 2) * k, y: -((y0 + y1) / 2) * k }
    this.requestDraw()
  }

  zoomBy (factor: number, sx = this.size.w / 2, sy = this.size.h / 2) {
    const { x, y, k } = this.view
    const k2 = clamp(k * factor, MIN_ZOOM, MAX_ZOOM)
    // Keep the world point under (sx, sy) fixed.
    const cx = sx - this.size.w / 2
    const cy = sy - this.size.h / 2
    this.view = { k: k2, x: cx - ((cx - x) * k2) / k, y: cy - ((cy - y) * k2) / k }
    this.requestDraw()
  }

  private centreOn (id: string) {
    const node = this.byId.get(id)
    if (!node || node.x === undefined) return
    this.view = { ...this.view, x: -node.x * this.view.k, y: -node.y! * this.view.k }
    this.requestDraw()
  }

  /** Drawn radius in world units: grows only with √zoom on screen. */
  private radius (n: SimNode) {
    return n.r / Math.sqrt(this.view.k)
  }

  private toWorld (sx: number, sy: number): [number, number] {
    const { x, y, k } = this.view
    return [(sx - this.size.w / 2 - x) / k, (sy - this.size.h / 2 - y) / k]
  }

  private nodeAt (sx: number, sy: number): SimNode | undefined {
    const [wx, wy] = this.toWorld(sx, sy)
    // Hit target a little larger than the mark.
    let best: SimNode | undefined
    let bestD = Infinity
    for (const n of this.nodes) {
      const d = Math.hypot(n.x! - wx, n.y! - wy) - this.radius(n) - 6 / this.view.k
      if (d < 0 && d < bestD) {
        best = n
        bestD = d
      }
    }
    return best
  }

  // ---- input ------------------------------------------------------------

  private local (e: PointerEvent | WheelEvent): [number, number] {
    const rect = this.canvas!.getBoundingClientRect()
    return [e.clientX - rect.left, e.clientY - rect.top]
  }

  private onPointerDown = (e: PointerEvent) => {
    const [sx, sy] = this.local(e)
    this.canvas!.setPointerCapture(e.pointerId)
    this.pointer = { id: e.pointerId, node: this.nodeAt(sx, sy), sx, sy, vx: this.view.x, vy: this.view.y, moved: false }
  }

  private onPointerMove = (e: PointerEvent) => {
    const [sx, sy] = this.local(e)
    const p = this.pointer
    if (p && p.id === e.pointerId) {
      if (Math.hypot(sx - p.sx, sy - p.sy) > 3) p.moved = true
      if (!p.moved) return
      if (p.node) {
        const [wx, wy] = this.toWorld(sx, sy)
        p.node.fx = wx
        p.node.fy = wy
        if (!reducedMotion.matches) this.sim?.alphaTarget(0.2).restart()
        else {
          p.node.x = wx
          p.node.y = wy
          this.requestDraw()
        }
      } else {
        this.view = { ...this.view, x: p.vx + sx - p.sx, y: p.vy + sy - p.sy }
        this.requestDraw()
      }
      this.hover = null
      return
    }
    const node = this.nodeAt(sx, sy)
    this.hover = node ? { node, x: sx, y: sy } : null
    this.canvas!.style.cursor = node ? 'pointer' : 'grab'
    this.requestDraw()
  }

  private onPointerUp = (e: PointerEvent) => {
    const p = this.pointer
    if (!p || p.id !== e.pointerId) return
    this.pointer = null
    if (p.node) {
      // Dragged nodes stay where they were put; plain clicks open the note.
      if (!p.moved) {
        this.dispatchEvent(new CustomEvent('memre-open', { detail: { id: p.node.id }, bubbles: true, composed: true }))
      }
      this.sim?.alphaTarget(0)
    }
  }

  /** The browser took the pointer (e.g. a touch became a scroll): never a click. */
  private onPointerCancel = (e: PointerEvent) => {
    if (this.pointer?.id !== e.pointerId) return
    this.pointer = null
    this.sim?.alphaTarget(0)
  }

  private onPointerLeave = () => {
    if (!this.pointer) {
      this.hover = null
      this.requestDraw()
    }
  }

  private onWheel = (e: WheelEvent) => {
    e.preventDefault()
    const [sx, sy] = this.local(e)
    this.zoomBy(Math.exp(-e.deltaY * (e.deltaMode === 1 ? 0.05 : 0.0015)), sx, sy)
  }

  private onKeyDown (e: KeyboardEvent) {
    const step = 60
    const moves: Record<string, () => void> = {
      ArrowLeft: () => (this.view.x += step),
      ArrowRight: () => (this.view.x -= step),
      ArrowUp: () => (this.view.y += step),
      ArrowDown: () => (this.view.y -= step),
      '+': () => this.zoomBy(1.25),
      '=': () => this.zoomBy(1.25),
      '-': () => this.zoomBy(0.8),
      '0': () => this.fit(),
    }
    const move = moves[e.key]
    if (!move) return
    e.preventDefault()
    move()
    this.requestDraw()
  }

  // ---- drawing ----------------------------------------------------------

  /** Resolve theme tokens through a probe element (handles `light-dark()`). */
  private readPalette = () => {
    const probe = document.createElement('span')
    probe.style.display = 'none'
    this.renderRoot.appendChild(probe)
    const resolve = (token: string, fallback: string) => {
      probe.style.color = fallback
      probe.style.color = `var(${token}, ${fallback})`
      return getComputedStyle(probe).color
    }
    this.palette = {
      text: resolve('--film-color-text', 'CanvasText'),
      muted: resolve('--film-color-text-muted', 'GrayText'),
      primary: resolve('--film-color-primary', 'LinkText'),
      background: resolve('--film-color-background', 'Canvas'),
    }
    probe.remove()
    this.requestDraw()
  }

  private requestDraw () {
    if (this.frame) return
    this.frame = requestAnimationFrame(() => {
      this.frame = 0
      this.draw()
    })
  }

  /** The node being looked at (hover beats focus) and its neighbours. */
  private highlighted (): { centre: string | null; set: Set<string> | null } {
    const centre = this.hover?.node.id ?? (this.focusId && this.byId.has(this.focusId) ? this.focusId : null)
    if (!centre) return { centre: null, set: null }
    return { centre, set: new Set([centre, ...(this.adjacent.get(centre)?.keys() ?? [])]) }
  }

  private draw () {
    const ctx = this.ctx
    if (!ctx) return
    const { w, h, dpr } = this.size
    const { x, y, k } = this.view
    const pal = this.palette
    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.clearRect(0, 0, this.canvas!.width, this.canvas!.height)
    ctx.setTransform(dpr * k, 0, 0, dpr * k, dpr * (w / 2 + x), dpr * (h / 2 + y))

    const { centre, set } = this.highlighted()

    // Edges: one hue, magnitude in width and opacity.
    ctx.lineCap = 'round'
    for (const l of this.links) {
      const lit = centre !== null && (l.source.id === centre || l.target.id === centre)
      const dim = set !== null && !lit
      ctx.globalAlpha = dim ? 0.06 : lit ? 0.35 + 0.65 * l.edge.score : 0.12 + 0.5 * l.edge.score
      ctx.strokeStyle = lit ? pal.text : pal.muted
      ctx.lineWidth = (0.75 + 2.5 * l.edge.score) / k
      ctx.beginPath()
      ctx.moveTo(l.source.x!, l.source.y!)
      ctx.lineTo(l.target.x!, l.target.y!)
      ctx.stroke()
    }

    // Nodes, with a 2px surface ring so overlaps stay legible.
    for (const n of this.nodes) {
      const dim = set !== null && !set.has(n.id)
      const isFocus = n.id === this.focusId
      ctx.globalAlpha = dim ? 0.25 : 1
      ctx.beginPath()
      ctx.arc(n.x!, n.y!, this.radius(n), 0, Math.PI * 2)
      ctx.fillStyle = isFocus ? pal.primary : n.id === centre ? pal.text : pal.muted
      ctx.fill()
      ctx.lineWidth = 2 / k
      ctx.strokeStyle = pal.background
      ctx.stroke()
    }

    this.drawLabels(centre, set)
    ctx.globalAlpha = 1
  }

  /**
   * Labels, placed greedily in priority order (the note being looked at, its
   * neighbours by score, then the best-connected notes) and skipped where they
   * would overlap one already drawn. Every label is still in the tooltip and
   * the table.
   */
  private drawLabels (centre: string | null, set: Set<string> | null) {
    const ctx = this.ctx!
    const { k } = this.view
    const pal = this.palette
    let candidates: SimNode[]
    if (set && centre) {
      const edges = this.adjacent.get(centre)
      candidates = [...set]
        .map(id => this.byId.get(id)!)
        .sort((a, b) => rank(b) - rank(a))
      function rank (n: SimNode) {
        return n.id === centre ? Infinity : (edges?.get(n.id)?.score ?? 0)
      }
    } else if (k >= LABEL_ZOOM) {
      candidates = [...this.nodes].sort((a, b) => b.note.degree - a.note.degree)
    } else {
      candidates = this.focusId && this.byId.has(this.focusId) ? [this.byId.get(this.focusId)!] : []
    }

    const fontPx = 12
    ctx.font = `${fontPx / k}px system-ui, sans-serif`
    ctx.textAlign = 'center'
    ctx.textBaseline = 'top'
    ctx.lineJoin = 'round'
    ctx.globalAlpha = 1
    const placed: [number, number, number, number][] = []
    const gap = 2 / k
    for (const n of candidates) {
      const label = n.note.title.length > 32 ? n.note.title.slice(0, 31) + '…' : n.note.title
      const w = ctx.measureText(label).width
      const x0 = n.x! - w / 2
      const y0 = n.y! + this.radius(n) + 3 / k
      const box: [number, number, number, number] = [x0 - gap, y0 - gap, x0 + w + gap, y0 + fontPx / k + gap]
      if (placed.some(p => box[0] < p[2] && box[2] > p[0] && box[1] < p[3] && box[3] > p[1])) continue
      placed.push(box)
      ctx.lineWidth = 3 / k
      ctx.strokeStyle = pal.background
      ctx.strokeText(label, n.x!, y0)
      ctx.fillStyle = n.id === centre || n.id === this.focusId ? pal.text : pal.muted
      ctx.fillText(label, n.x!, y0)
    }
  }

  // ---- render -----------------------------------------------------------

  private renderTooltip () {
    const h = this.hover
    if (!h) return nothing
    const n = h.node.note
    const toFocus = this.focusId && this.focusId !== n.id ? this.adjacent.get(this.focusId)?.get(n.id) : undefined
    const left = Math.min(h.x + 14, this.size.w - 260)
    const top = Math.min(h.y + 14, this.size.h - 120)
    return html`
      <div class="tooltip" role="presentation" style="left:${Math.max(4, left)}px; top:${Math.max(4, top)}px">
        <strong>${n.title}</strong>
        ${n.tags.length ? html`<div class="muted">${n.tags.map(t => `#${t}`).join(' ')}</div>` : nothing}
        <div class="muted">${n.degree} connection${n.degree === 1 ? '' : 's'}</div>
        ${toFocus
          ? html`<div class="why">
              <span><b>${toFocus.score.toFixed(2)}</b> similarity to the current note</span>
              <span>text ${toFocus.text.toFixed(2)} · tags ${toFocus.tags.toFixed(2)}${toFocus.linked ? ' · linked' : ''}</span>
            </div>`
          : nothing}
      </div>
    `
  }

  render () {
    return html`
      <canvas
        tabindex="0"
        role="img"
        aria-label="Graph of ${this.nodes.length} notes and ${this.links.length} connections. Arrow keys pan, plus and minus zoom, 0 fits. The table below lists the same connections."
        @pointerdown=${this.onPointerDown}
        @pointermove=${this.onPointerMove}
        @pointerup=${this.onPointerUp}
        @pointercancel=${this.onPointerCancel}
        @pointerleave=${this.onPointerLeave}
        @keydown=${this.onKeyDown}
      ></canvas>
      <film-button-group class="controls" label="Zoom" attached>
        <film-button size="small" variant="neutral" @click=${() => this.zoomBy(1.25)} aria-label="Zoom in">+</film-button>
        <film-button size="small" variant="neutral" @click=${() => this.zoomBy(0.8)} aria-label="Zoom out">−</film-button>
        <film-button size="small" variant="neutral" @click=${() => this.fit()}>Fit</film-button>
      </film-button-group>
      ${this.renderTooltip()}
    `
  }

  static styles = css`
    :host {
      display: block;
      position: relative;
      overflow: hidden;
      min-height: 16rem;
      border: var(--border-thin) solid var(--film-color-border);
      background: var(--film-color-background);
    }
    canvas {
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
      cursor: grab;
      touch-action: none;
    }
    canvas:active {
      cursor: grabbing;
    }
    canvas:focus-visible {
      outline: 2px solid var(--film-color-focus);
      outline-offset: -2px;
    }
    .controls {
      position: absolute;
      right: var(--s-1);
      top: var(--s-1);
    }
    .tooltip {
      position: absolute;
      pointer-events: none;
      max-width: 250px;
      padding: var(--s-2) var(--s-1);
      display: flex;
      flex-direction: column;
      gap: var(--s-4);
      font-size: var(--s-1);
      color: var(--film-color-text);
      background: var(--film-color-surface);
      border: var(--border-thin) solid var(--film-color-border);
      box-shadow: 0 2px 8px rgb(0 0 0 / 0.15);
    }
    .muted {
      color: var(--film-color-text-muted);
    }
    .why {
      display: flex;
      flex-direction: column;
      padding-top: var(--s-3);
      border-top: var(--border-thin) solid var(--film-color-border);
    }
  `
}

function clamp (v: number, lo: number, hi: number) {
  return Math.max(lo, Math.min(hi, v))
}

customElements.define('memre-graph', MemreGraph)

declare global {
  interface HTMLElementTagNameMap {
    'memre-graph': MemreGraph
  }
}
