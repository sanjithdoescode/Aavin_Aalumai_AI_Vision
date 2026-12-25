import * as React from "react"

import { Button } from "@/components/motion/button/base"
import { cn } from "@/lib/utils"

export type RailTocItem = { id: string; label: string; depth?: number; badge?: string | number }

const RAIL_X = 5
const LABEL_GAP = 14
const TRAVEL_SPRING = { stiffness: 140, damping: 26, mass: 0.6 }
const TURN_SPRING = { stiffness: 260, damping: 30, mass: 1 }
// rail length the plane must back up before it turns around, so scroll jitter can't flip it
const TURN_SLACK = 2

const PLANE = "M12 2 20.5 21 12 17.5 3.5 21z"
// the plane is narrower than a dot, so the rail and dots under it are cut away
const PLANE_HOLE = 4

const useIsoLayoutEffect =
  typeof window !== "undefined" ? React.useLayoutEffect : React.useEffect

type Point = { x: number; y: number }
type Geometry = { nodes: Point[]; d: string; width: number; height: number }

type SpringState = {
  value: number
  velocity: number
  target: number
}

function stepSpring(
  state: SpringState,
  config: { stiffness: number; damping: number; mass: number },
  dt: number,
  restDelta = 0.05,
  restSpeed = 0.05,
): boolean {
  const displacement = state.value - state.target
  const springForce = -config.stiffness * displacement
  const dampingForce = -config.damping * state.velocity
  const acceleration = (springForce + dampingForce) / config.mass
  state.velocity += acceleration * dt
  state.value += state.velocity * dt
  if (Math.abs(state.target - state.value) <= restDelta && Math.abs(state.velocity) <= restSpeed) {
    state.value = state.target
    state.velocity = 0
    return true
  }
  return false
}

function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = React.useState(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false
    return window.matchMedia("(prefers-reduced-motion: reduce)").matches
  })

  React.useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)")
    const update = () => setReduced(mq.matches)
    update()
    mq.addEventListener?.("change", update)
    return () => mq.removeEventListener?.("change", update)
  }, [])

  return reduced
}

function buildPath(nodes: Point[]) {
  const points: Point[] = [{ x: nodes[0].x, y: 0 }, nodes[0]]
  for (let i = 1; i < nodes.length; i++) {
    const from = nodes[i - 1]
    const to = nodes[i]
    if (from.x !== to.x) {
      const bend = (to.y - from.y) * 0.3
      points.push({ x: from.x, y: from.y + bend }, { x: to.x, y: to.y - bend })
    }
    points.push(to)
  }
  return points.map((p, i) => `${i ? "L" : "M"}${p.x} ${p.y}`).join(" ")
}

// the rail only ever runs downward, so y is monotonic along its length
function lengthAtY(path: SVGPathElement, total: number, y: number) {
  let lo = 0
  let hi = total
  for (let i = 0; i < 24; i++) {
    const mid = (lo + hi) / 2
    if (path.getPointAtLength(mid).y < y) lo = mid
    else hi = mid
  }
  return hi
}

export type RailTocProps = React.ComponentProps<"nav"> & {
  items: RailTocItem[]
  containerRef?: React.RefObject<HTMLElement | null>
  offset?: number
  indent?: number
  title?: string
  activeId?: string
  onSelectItem?: (item: RailTocItem, index: number) => void
}

const RailToc = ({
  className,
  items,
  containerRef,
  offset = 96,
  indent = 14,
  title = "On this page",
  activeId,
  onSelectItem,
  ...props
}: RailTocProps) => {
  const reduceMotion = usePrefersReducedMotion()
  const maskId = `rail-toc-${React.useId().replace(/[^\w-]/g, "")}`

  const listRef = React.useRef<HTMLUListElement>(null)
  const rowRefs = React.useRef<(HTMLLIElement | null)[]>([])
  const pathRef = React.useRef<SVGPathElement>(null)
  const filledPathRef = React.useRef<SVGPathElement>(null)
  const planeRef = React.useRef<HTMLDivElement>(null)
  const holeRefs = React.useRef<(SVGCircleElement | null)[]>([])

  const [geometry, setGeometry] = React.useState<Geometry>()
  const [reached, setReached] = React.useState(1)

  const lengths = React.useRef<number[]>([])
  const total = React.useRef(0)
  const placed = React.useRef(false)
  const pinned = React.useRef<number | null>(null)
  const userScrolled = React.useRef(false)
  const facing = React.useRef<1 | -1>(1)
  const turnFrom = React.useRef(0)

  const travelState = React.useRef<SpringState>({ value: 0, velocity: 0, target: 0 })
  const turnState = React.useRef<SpringState>({ value: 180, velocity: 0, target: 180 })
  const rafRef = React.useRef<number | null>(null)
  const lastFrameRef = React.useRef<number | null>(null)

  const applyPose = React.useCallback((l: number, angleOverride?: number) => {
    const path = pathRef.current
    const length = total.current
    if (!path || !length) return

    const clamped = Math.max(0, Math.min(length, l))
    const at = path.getPointAtLength(clamped)
    const behind = path.getPointAtLength(Math.max(0, clamped - 1))
    const ahead = path.getPointAtLength(Math.min(length, clamped + 1))

    holeRefs.current.forEach((hole) => {
      hole?.setAttribute("cx", `${at.x}`)
      hole?.setAttribute("cy", `${at.y}`)
    })

    const rawAngle =
      (Math.atan2(ahead.y - behind.y, ahead.x - behind.x) * 180) / Math.PI +
      90 +
      (facing.current < 0 ? 180 : 0)
    // unwrapped against the current heading so the turn spring takes the short way round
    const prev = turnState.current.target
    const nextHeading = rawAngle + 360 * Math.round((prev - rawAngle) / 360)
    turnState.current.target = nextHeading

    const renderAngle = angleOverride ?? turnState.current.value
    if (planeRef.current) {
      planeRef.current.style.transform = `translate3d(${at.x}px, ${at.y}px, 0) rotate(${renderAngle}deg)`
    }

    if (filledPathRef.current) {
      const fraction = Math.max(0, Math.min(1, clamped / length))
      filledPathRef.current.style.strokeDashoffset = `${1 - fraction}`
    }

    const nextReached = lengths.current.filter((n) => n <= clamped + 0.5).length
    setReached((prevReached) => (prevReached === nextReached ? prevReached : nextReached))
  }, [])

  const stopLoop = React.useCallback(() => {
    if (rafRef.current !== null && typeof window !== "undefined") {
      window.cancelAnimationFrame(rafRef.current)
      rafRef.current = null
    }
    lastFrameRef.current = null
  }, [])

  const startLoop = React.useCallback(() => {
    if (typeof window === "undefined" || typeof window.requestAnimationFrame !== "function") {
      travelState.current.value = travelState.current.target
      travelState.current.velocity = 0
      applyPose(travelState.current.value)
      turnState.current.value = turnState.current.target
      turnState.current.velocity = 0
      applyPose(travelState.current.value, turnState.current.value)
      return
    }
    if (rafRef.current !== null) return

    const tick = (now: number) => {
      const prevTime = lastFrameRef.current ?? now
      lastFrameRef.current = now
      const dt = Math.min(0.05, Math.max(0.001, (now - prevTime) / 1000))

      const travelDone = stepSpring(travelState.current, TRAVEL_SPRING, dt)
      applyPose(travelState.current.value)
      const turnDone = stepSpring(turnState.current, TURN_SPRING, dt, 0.1, 0.1)
      applyPose(travelState.current.value, turnState.current.value)

      if (travelDone && turnDone) {
        rafRef.current = null
        lastFrameRef.current = null
      } else {
        rafRef.current = window.requestAnimationFrame(tick)
      }
    }

    rafRef.current = window.requestAnimationFrame(tick)
  }, [applyPose])

  React.useEffect(() => stopLoop, [stopLoop])

  const aim = React.useCallback(
    (next: number, snap = false) => {
      const from = turnFrom.current
      if ((next - from) * facing.current > 0) turnFrom.current = next
      else if (Math.abs(next - from) > TURN_SLACK) {
        facing.current = facing.current > 0 ? -1 : 1
        turnFrom.current = next
      }

      travelState.current.target = next
      if (snap || reduceMotion) {
        stopLoop()
        travelState.current.value = next
        travelState.current.velocity = 0
        applyPose(next)
        turnState.current.value = turnState.current.target
        turnState.current.velocity = 0
        applyPose(next, turnState.current.value)
      } else {
        startLoop()
      }
    },
    [applyPose, reduceMotion, startLoop, stopLoop],
  )

  const sync = React.useCallback(() => {
    const nodes = lengths.current
    if (!nodes.length) return

    if (activeId !== undefined) {
      const idx = items.findIndex((item) => item.id === activeId)
      const next = nodes[idx >= 0 ? idx : 0]
      const isInitial = !placed.current
      placed.current = true
      aim(next, isInitial)
      return
    }

    // a clicked heading holds the plane until the reader scrolls, since headings near the end can't scroll up to the anchor
    if (pinned.current !== null) {
      aim(nodes[pinned.current] ?? nodes[0])
      return
    }

    const scroller = containerRef?.current
    const scrollTop = scroller ? scroller.scrollTop : window.scrollY
    const viewHeight = scroller ? scroller.clientHeight : window.innerHeight
    const scrollHeight = scroller
      ? scroller.scrollHeight
      : document.documentElement.scrollHeight
    const originTop = scroller ? scroller.getBoundingClientRect().top : 0

    // the anchor starts at the top edge and sweeps to the bottom near the end, so the first and last headings are both reachable
    const remaining = Math.max(0, scrollHeight - viewHeight - scrollTop)
    const line = Math.min(offset, scrollTop)
    const anchor = line + Math.max(0, viewHeight - line - remaining)

    const tops = items.map((item) => {
      const el = document.getElementById(item.id)
      return el ? el.getBoundingClientRect().top - originTop : Infinity
    })

    let index = -1
    for (let i = tops.length - 1; i >= 0; i--) {
      if (tops[i] <= anchor) {
        index = i
        break
      }
    }
    let next: number
    if (index === -1) next = nodes[0]
    else if (index === nodes.length - 1) next = nodes[index]
    else {
      const span = tops[index + 1] - tops[index]
      const progress = span > 0 ? (anchor - tops[index]) / span : 0
      next =
        nodes[index] +
        Math.min(1, Math.max(0, progress)) * (nodes[index + 1] - nodes[index])
    }

    const isInitial = !placed.current
    placed.current = true
    aim(next, isInitial)
  }, [activeId, containerRef, items, offset, aim])

  useIsoLayoutEffect(() => {
    const list = listRef.current
    if (!list || !items.length) return

    const measure = () => {
      const nodes = items.map((item, i) => {
        const row = rowRefs.current[i]
        return {
          x: RAIL_X + (item.depth ?? 0) * indent,
          y: row ? row.offsetTop + row.offsetHeight / 2 : 0,
        }
      })
      setGeometry({
        nodes,
        d: buildPath(nodes),
        width: Math.max(...nodes.map((n) => n.x)) + RAIL_X + 4,
        height: list.offsetHeight,
      })
    }

    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(list)
    document.fonts?.ready.then(measure).catch(() => {})
    return () => ro.disconnect()
  }, [items, indent])

  useIsoLayoutEffect(() => {
    const path = pathRef.current
    if (!path || !geometry) return
    total.current = path.getTotalLength()
    lengths.current = geometry.nodes.map((n) =>
      lengthAtY(path, total.current, n.y),
    )
    sync()
    applyPose(travelState.current.value)
  }, [geometry, sync, applyPose])

  React.useEffect(() => {
    if (activeId !== undefined) {
      sync()
      return
    }
    const scroller = containerRef?.current ?? window
    const onIntent = () => {
      userScrolled.current = true
    }
    const onScroll = () => {
      if (pinned.current !== null && userScrolled.current) pinned.current = null
      sync()
    }
    scroller.addEventListener("scroll", onScroll, { passive: true })
    scroller.addEventListener("wheel", onIntent, { passive: true })
    scroller.addEventListener("touchstart", onIntent, { passive: true })
    scroller.addEventListener("pointerdown", onIntent)
    window.addEventListener("keydown", onIntent)
    window.addEventListener("resize", sync)
    return () => {
      scroller.removeEventListener("scroll", onScroll)
      scroller.removeEventListener("wheel", onIntent)
      scroller.removeEventListener("touchstart", onIntent)
      scroller.removeEventListener("pointerdown", onIntent)
      window.removeEventListener("keydown", onIntent)
      window.removeEventListener("resize", sync)
    }
  }, [activeId, containerRef, sync])

  const select = (index: number) => {
    const item = items[index]
    if (onSelectItem) {
      onSelectItem(item, index)
      if (activeId !== undefined) return
    }
    const el = document.getElementById(item.id)
    if (!el) return
    pinned.current = index
    userScrolled.current = false
    sync()
    const scroller = containerRef?.current
    const top = scroller
      ? el.getBoundingClientRect().top -
        scroller.getBoundingClientRect().top +
        scroller.scrollTop
      : el.getBoundingClientRect().top + window.scrollY
    const behavior = reduceMotion ? "auto" : "smooth"
    ;(scroller ?? window).scrollTo({ top: top - offset, behavior })
  }

  const controlledIndex =
    activeId !== undefined ? items.findIndex((item) => item.id === activeId) : -1
  const active =
    activeId !== undefined
      ? Math.max(0, controlledIndex)
      : Math.max(0, reached - 1)
  const railColor =
    "[--rail:color-mix(in_oklab,var(--foreground)_45%,var(--background))]"

  return (
    <nav
      data-slot="rail-toc"
      aria-label={title}
      className={cn("w-max text-sm", railColor, className)}
      {...props}
    >
      <p
        data-slot="rail-toc-title"
        className="mb-3 flex items-center gap-2 font-medium text-foreground/70"
      >
        <svg
          viewBox="0 0 16 16"
          className="-ml-0.5 h-3.5 w-3.5"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          aria-hidden
        >
          <path d="M2 4h12M2 8h8M2 12h10" />
        </svg>
        {title}
      </p>

      <ul ref={listRef} data-slot="rail-toc-list" className="relative">
        {geometry && (
          <svg
            className="pointer-events-none absolute left-0 top-0 overflow-visible"
            width={geometry.width}
            height={geometry.height}
            aria-hidden
          >
            <linearGradient
              id={`${maskId}-fade`}
              gradientUnits="userSpaceOnUse"
              x1={0}
              y1={0}
              x2={0}
              y2={geometry.nodes[0].y - 4}
            >
              <stop offset="0" stopColor="black" />
              <stop offset="1" stopColor="white" />
            </linearGradient>
            <mask
              id={maskId}
              maskUnits="userSpaceOnUse"
              x={-8}
              y={-8}
              width={geometry.width + 16}
              height={geometry.height + 16}
            >
              <rect
                x={-8}
                y={-8}
                width={geometry.width + 16}
                height={geometry.height + 16}
                fill={`url(#${maskId}-fade)`}
              />
              {geometry.nodes.map((node, i) => (
                <circle key={i} cx={node.x} cy={node.y} r={4} fill="black" />
              ))}
              <circle
                ref={(el) => {
                  holeRefs.current[0] = el
                }}
                r={PLANE_HOLE}
                fill="black"
              />
            </mask>
            <mask
              id={`${maskId}-nodes`}
              maskUnits="userSpaceOnUse"
              x={-8}
              y={-8}
              width={geometry.width + 16}
              height={geometry.height + 16}
            >
              <rect
                x={-8}
                y={-8}
                width={geometry.width + 16}
                height={geometry.height + 16}
                fill="white"
              />
              <circle
                ref={(el) => {
                  holeRefs.current[1] = el
                }}
                r={PLANE_HOLE}
                fill="black"
              />
            </mask>
            <g mask={`url(#${maskId})`}>
              <path
                ref={pathRef}
                d={geometry.d}
                fill="none"
                strokeWidth="1.25"
                strokeDasharray="2 5"
                strokeLinecap="round"
                strokeLinejoin="round"
                className="stroke-foreground/25"
              />
              <path
                ref={filledPathRef}
                d={geometry.d}
                fill="none"
                strokeWidth="1.25"
                stroke="var(--rail)"
                strokeLinejoin="round"
                pathLength={1}
                strokeDasharray={1}
                strokeDashoffset={1}
              />
            </g>
            <g mask={`url(#${maskId}-nodes)`}>
              {geometry.nodes.map((node, i) => {
                const covered = i < reached
                return (
                  <circle
                    key={items[i]?.id ?? i}
                    cx={node.x}
                    cy={node.y}
                    r={covered ? 3 : 3.25}
                    strokeWidth="1.25"
                    className={cn(
                      "transition-[fill,stroke] duration-200",
                      covered
                        ? "fill-[var(--rail)] stroke-[var(--rail)]"
                        : "fill-transparent stroke-foreground/30",
                    )}
                  />
                )
              })}
            </g>
          </svg>
        )}

        {geometry && (
          <div
            ref={planeRef}
            data-slot="rail-toc-plane"
            className="pointer-events-none absolute left-0 top-0 -ml-2 -mt-2 h-4 w-4 text-foreground will-change-transform [filter:drop-shadow(0_0_2px_rgb(0_0_0/0.35))]"
            aria-hidden
          >
            <svg viewBox="0 0 24 24" className="h-4 w-4 overflow-visible">
              <path
                d={PLANE}
                fill="currentColor"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeLinejoin="round"
              />
            </svg>
          </div>
        )}

        {items.map((item, i) => {
          const isActive = i === active
          return (
            <li
              key={item.id}
              ref={(el) => {
                rowRefs.current[i] = el
              }}
            >
              <Button
                variant="ghost"
                size="sm"
                onClick={() => select(i)}
                aria-current={
                  isActive
                    ? activeId !== undefined
                      ? "page"
                      : "location"
                    : undefined
                }
                className={cn(
                  "flex h-auto w-full cursor-pointer items-center justify-between gap-2 rounded-md py-2 pr-2 text-left leading-5 transition-colors duration-200 hover:bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-foreground/20",
                  isActive
                    ? "font-semibold text-foreground"
                    : "font-normal text-foreground/60 hover:text-foreground/90",
                )}
                style={{
                  paddingLeft: RAIL_X + (item.depth ?? 0) * indent + LABEL_GAP,
                }}
              >
                <span className="truncate">{item.label}</span>
                {item.badge !== undefined && (
                  <span className="shrink-0 rounded-full border border-slate-200 bg-slate-100 px-1.5 py-0.5 text-[11px] font-semibold leading-none tabular-nums text-slate-700">
                    {item.badge}
                  </span>
                )}
              </Button>
            </li>
          )
        })}
      </ul>
    </nav>
  )
}

export { RailToc }
export default RailToc
