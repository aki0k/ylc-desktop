import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { useI18n } from "@/i18n";
import type { DensityBucket, HighlightMarker, PaidTier } from "@/types/api";
import { formatClockDelta } from "@/entries/reader/timeline";

const TIER_DOT_COLOR: Record<PaidTier, string> = {
  1: "#1E88E5",
  2: "#00E5FF",
  3: "#1DE9B6",
  4: "#FFCA28",
  5: "#F57C00",
  6: "#E91E63",
  7: "#E62117",
};

// Initial letter colour on a coin: the light tiers (cyan, teal, amber) need dark ink.
const TIER_COIN_TEXT: Record<PaidTier, string> = {
  1: "#FFFFFF",
  2: "#0B1A1F",
  3: "#08201B",
  4: "#231A00",
  5: "#FFFFFF",
  6: "#FFFFFF",
  7: "#FFFFFF",
};

const MEMBER_DOT_COLOR = "#12A150";
const INK = "#120D22";
const PAD_X = 20;
const BARS_TOP = 16;
const AXIS_GAP = 16;
const LABEL_H = 16;
const COIN_R = 8;

/** Paid events whose coins would touch are drawn as one coin; the lead is the highest tier. */
interface MarkerCluster {
  x: number;
  lead: HighlightMarker;
  items: HighlightMarker[];
}

interface CoinHit {
  x: number;
  y: number;
  cluster: MarkerCluster;
}

export interface ScrubBarProps {
  oldestT: number | null;
  newestT: number | null;
  playheadT: number | null;
  isLive: boolean;
  frozen: boolean;
  buckets: readonly DensityBucket[];
  markers: readonly HighlightMarker[];
  onSeek: (targetTime: number) => void;
  onGoLive: () => void;
}

interface HoverState {
  pct: number;
  text: string;
  markerSeq: number | null;
}

const clamp01 = (v: number): number => Math.min(1, Math.max(0, v));

const markerColor = (marker: HighlightMarker): string => {
  if (marker.kind === "membership") return MEMBER_DOT_COLOR;
  return TIER_DOT_COLOR[marker.tier ?? 1];
};

const markerTextColor = (marker: HighlightMarker): string =>
  marker.kind === "membership" ? "#FFFFFF" : TIER_COIN_TEXT[marker.tier ?? 1];

const markerRank = (marker: HighlightMarker): number =>
  marker.kind === "membership" ? 0 : (marker.tier ?? 1);

const initialOf = (name: string): string =>
  (name.replace(/^@+/, "").trim()[0] ?? "?").toUpperCase();

const formatTickLabel = (deltaFromNewestMs: number, liveLabel: string, frozen: boolean): string => {
  if (deltaFromNewestMs <= 500) {
    return frozen ? "0:00" : liveLabel;
  }
  return `−${formatClockDelta(deltaFromNewestMs)}`;
};

const pickTickCount = (widthPx: number, spanMs: number): number => {
  if (spanMs <= 5_000) return 2;
  if (widthPx < 280) return 3;
  if (widthPx < 520) return 4;
  return 5;
};

const formatRateValue = (msgsPerSec: number): string => {
  if (msgsPerSec <= 0) return "0";
  if (msgsPerSec < 1) return msgsPerSec.toFixed(1);
  return String(Math.round(msgsPerSec));
};

export const ScrubBar = ({
  oldestT,
  newestT,
  playheadT,
  isLive,
  frozen,
  buckets,
  markers,
  onSeek,
  onGoLive,
}: ScrubBarProps) => {
  const { t } = useI18n();
  const trackRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const draggingRef = useRef(false);
  const dragMovedRef = useRef(false);
  const downXRef = useRef(0);

  const [size, setSize] = useState<{ w: number; h: number }>({ w: 0, h: 0 });
  const [hover, setHover] = useState<HoverState | null>(null);

  const hasRange = oldestT !== null && newestT !== null && newestT >= oldestT;
  const effectiveOldest = hasRange ? oldestT : 0;
  const effectiveNewest = hasRange ? newestT : 0;
  const spanMs = Math.max(1, effectiveNewest - effectiveOldest);
  const clampedPlayhead =
    hasRange && playheadT !== null
      ? Math.min(effectiveNewest, Math.max(effectiveOldest, playheadT))
      : effectiveNewest;

  const headFraction = hasRange
    ? effectiveNewest === effectiveOldest
      ? 1
      : clamp01((clampedPlayhead - effectiveOldest) / spanMs)
    : 1;

  const headPct = useMemo(() => {
    if (size.w <= PAD_X * 2) return headFraction * 100;
    const x = PAD_X + headFraction * (size.w - PAD_X * 2);
    const tagInset = Math.min(30, size.w / 2);
    return (Math.min(size.w - tagInset, Math.max(tagInset, x)) / size.w) * 100;
  }, [headFraction, size.w]);

  const headLabel = useMemo(() => {
    if (!hasRange) return frozen ? "0:00" : t("reader.live");
    if (isLive && !frozen) return t("reader.live");
    const behind = Math.max(0, effectiveNewest - clampedPlayhead);
    if (behind < 1_000) return frozen ? "0:00" : t("reader.live");
    return `−${formatClockDelta(behind)}`;
  }, [hasRange, frozen, isLive, effectiveNewest, clampedPlayhead, t]);

  useEffect(() => {
    const el = trackRef.current;
    if (!el) return;

    const update = () => {
      const rect = el.getBoundingClientRect();
      setSize((prev) =>
        prev.w === Math.round(rect.width) && prev.h === Math.round(rect.height)
          ? prev
          : { w: Math.round(rect.width), h: Math.round(rect.height) },
      );
    };

    update();

    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(update);
      ro.observe(el);
      return () => ro.disconnect();
    }

    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, []);

  const xToTime = useCallback(
    (localX: number): number => {
      if (!hasRange) return effectiveNewest;
      const innerW = Math.max(1, size.w - PAD_X * 2);
      const frac = clamp01((localX - PAD_X) / innerW);
      return Math.round(effectiveOldest + frac * spanMs);
    },
    [hasRange, effectiveOldest, effectiveNewest, spanMs, size.w],
  );

  const timeToX = useCallback(
    (ts: number): number => {
      const innerW = Math.max(1, size.w - PAD_X * 2);
      const frac = effectiveNewest === effectiveOldest ? 1 : clamp01((ts - effectiveOldest) / spanMs);
      return PAD_X + frac * innerW;
    },
    [effectiveOldest, effectiveNewest, spanMs, size.w],
  );

  const clusters = useMemo((): MarkerCluster[] => {
    if (!hasRange || markers.length === 0) return [];
    const sorted = markers
      .filter((m) => m.t >= effectiveOldest && m.t <= effectiveNewest)
      .sort((a, b) => a.t - b.t);
    const out: MarkerCluster[] = [];
    let firstX = 0;
    for (const m of sorted) {
      const x = timeToX(m.t);
      const last = out[out.length - 1];
      if (last && x - firstX < COIN_R * 2 + 3) {
        last.items.push(m);
        if (markerRank(m) > markerRank(last.lead)) last.lead = m;
        last.x = (firstX + x) / 2;
      } else {
        out.push({ x, lead: m, items: [m] });
        firstX = x;
      }
    }
    return out;
  }, [hasRange, markers, effectiveOldest, effectiveNewest, timeToX]);

  // Coin centres from the last draw pass; hit testing uses the same geometry that was painted.
  const coinHitsRef = useRef<CoinHit[]>([]);

  const findHitCluster = useCallback((localX: number, localY: number): MarkerCluster | null => {
    let best: CoinHit | null = null;
    let bestDist = COIN_R + 5;
    for (const hit of coinHitsRef.current) {
      const dist = Math.hypot(hit.x - localX, hit.y - localY);
      if (dist <= bestDist) {
        bestDist = dist;
        best = hit;
      }
    }
    return best?.cluster ?? null;
  }, []);

  const findBucketRate = useCallback(
    (ts: number): number => {
      for (let i = 0; i < buckets.length; i++) {
        const b = buckets[i];
        if (!b) continue;
        if (ts >= b.start_t && ts <= b.end_t) {
          const sec = Math.max(1, (b.end_t - b.start_t) / 1000);
          return b.count / sec;
        }
      }
      return 0;
    },
    [buckets],
  );

  // Canvas draw pass: one rounded capsule per density bucket. A bucket holding a paid event
  // takes that event's colour and wears a coin with the sender's initial ("lollipop").
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || size.w <= 0 || size.h <= 0) return;

    const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 2) : 1;
    const pixelW = Math.round(size.w * dpr);
    const pixelH = Math.round(size.h * dpr);
    if (canvas.width !== pixelW || canvas.height !== pixelH) {
      canvas.width = pixelW;
      canvas.height = pixelH;
    }

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, size.w, size.h);

    const innerW = Math.max(1, size.w - PAD_X * 2);
    const base = size.h - LABEL_H - AXIS_GAP;
    const maxBarH = Math.max(12, base - BARS_TOP);
    const headX = hasRange ? timeToX(clampedPlayhead) : PAD_X + innerW;
    const tickCount = pickTickCount(size.w, spanMs);
    const live = isLive && !frozen;

    // Equal-width columns. Height is count / busiest column, so a slow even
    // stretch still draws full columns instead of a row of time-bucket dots.
    const slot = Math.max(14, Math.min(28, innerW / 24));
    const colCount = Math.max(8, Math.min(64, Math.floor(innerW / slot)));
    const colSlot = innerW / colCount;
    const colW = Math.max(7, colSlot - 4);
    const counts = new Array<number>(colCount).fill(0);
    if (hasRange && spanMs > 0) {
      for (const bucket of buckets) {
        if (!bucket || bucket.count <= 0) continue;
        const mid = (bucket.start_t + bucket.end_t) / 2;
        const frac = clamp01((mid - effectiveOldest) / spanMs);
        const index = Math.min(colCount - 1, Math.floor(frac * colCount));
        counts[index] = (counts[index] ?? 0) + bucket.count;
      }
    }
    let maxCount = 1;
    for (const count of counts) if (count > maxCount) maxCount = count;

    const clusterByColumn = new Map<number, MarkerCluster>();
    const coinHits: CoinHit[] = [];
    for (const cluster of clusters) {
      const frac = spanMs > 0 ? clamp01((cluster.lead.t - effectiveOldest) / spanMs) : 1;
      const index = Math.min(colCount - 1, Math.floor(frac * colCount));
      if (!clusterByColumn.has(index)) clusterByColumn.set(index, cluster);
      else coinHits.push({ x: cluster.x, y: base - COIN_R - 2, cluster });
    }

    for (let index = 0; index < colCount; index++) {
      const count = counts[index] ?? 0;
      if (count <= 0) continue;
      const capX = PAD_X + index * colSlot + (colSlot - colW) / 2;
      const barH = (count / maxCount) * maxBarH;
      const midT = effectiveOldest + ((index + 0.5) / colCount) * spanMs;
      const watched = midT <= clampedPlayhead;
      const cluster = clusterByColumn.get(index);

      ctx.beginPath();
      ctx.roundRect(capX, base - barH, colW, barH, 4);
      ctx.fillStyle = cluster ? markerColor(cluster.lead) : watched ? "#FFD84D" : "#6C5D90";
      ctx.fill();
      if (cluster) {
        ctx.lineWidth = 2;
        ctx.strokeStyle = INK;
        ctx.stroke();
        coinHits.push({
          x: capX + colW / 2,
          y: Math.max(BARS_TOP + COIN_R, base - barH - COIN_R - 2),
          cluster,
        });
      }
    }

    // Rail under the bars, kept clear of the columns and the time labels.
    const railY = base + AXIS_GAP - 6;
    ctx.fillStyle = "#4E405F";
    ctx.fillRect(PAD_X, railY, innerW, 3);
    const watchedW = Math.max(0, headX - PAD_X);
    if (watchedW > 0) {
      ctx.fillStyle = live ? "#E53935" : "#FFD84D";
      ctx.fillRect(PAD_X, railY, watchedW, 3);
    }

    // Coins on top of their bars.
    for (const hit of coinHits) {
      const hovered = hover?.markerSeq === hit.cluster.lead.seq;
      const r = hovered ? COIN_R + 2 : COIN_R;
      const multi = hit.cluster.items.length > 1;
      ctx.beginPath();
      ctx.arc(hit.x, hit.y, r, 0, Math.PI * 2);
      ctx.fillStyle = markerColor(hit.cluster.lead);
      ctx.fill();
      ctx.lineWidth = hovered ? 3 : 2.5;
      ctx.strokeStyle = "#F3EEFF";
      ctx.stroke();
      ctx.fillStyle = markerTextColor(hit.cluster.lead);
      ctx.font = `700 ${multi ? 10 : 11}px "Lexend Deca", system-ui, sans-serif`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(multi ? `+${hit.cluster.items.length}` : initialOf(hit.cluster.lead.author), hit.x, hit.y + 0.5);
    }
    coinHitsRef.current = coinHits;

    // Playhead: white needle with a round knob on the rail.
    ctx.fillStyle = "#FFFFFF";
    ctx.fillRect(headX - 1, BARS_TOP - 2, 2, railY - BARS_TOP + 6);
    ctx.beginPath();
    ctx.arc(headX, railY + 1, 7, 0, Math.PI * 2);
    ctx.fillStyle = live ? "#E53935" : "#FFD84D";
    ctx.fill();
    ctx.lineWidth = 3;
    ctx.strokeStyle = INK;
    ctx.stroke();

    // Range labels, inset so the first and last never clip.
    ctx.font = '600 12px "Lexend Deca", system-ui, sans-serif';
    ctx.textBaseline = "alphabetic";
    for (let i = 0; i < tickCount; i++) {
      const frac = i / (tickCount - 1);
      const tx = PAD_X + frac * innerW;
      const tickTime = effectiveOldest + frac * spanMs;
      const delta = Math.max(0, effectiveNewest - tickTime);
      const label = hasRange
        ? formatTickLabel(delta, t("reader.live"), frozen)
        : i === tickCount - 1
          ? t("reader.live")
          : "—";

      if (i === 0) ctx.textAlign = "left";
      else if (i === tickCount - 1) ctx.textAlign = "right";
      else ctx.textAlign = "center";

      ctx.fillStyle = i === tickCount - 1 && !frozen ? "#FF8A8A" : "#CFC5E8";
      ctx.fillText(label, tx, size.h - 7);
    }

    ctx.restore();
  }, [
    size,
    hasRange,
    effectiveOldest,
    effectiveNewest,
    spanMs,
    clampedPlayhead,
    isLive,
    frozen,
    buckets,
    clusters,
    hover,
    timeToX,
    t,
  ]);

  const updateHover = useCallback(
    (clientX: number, clientY: number) => {
      const el = trackRef.current;
      if (!el || !hasRange) {
        setHover(null);
        return;
      }
      const rect = el.getBoundingClientRect();
      const localX = clientX - rect.left;
      const clampedX = Math.min(rect.width - PAD_X, Math.max(PAD_X, localX));
      const pct = rect.width > 0 ? (clampedX / rect.width) * 100 : 50;

      const hit = findHitCluster(localX, clientY - rect.top);
      if (hit) {
        const prefix = hit.lead.amount ? hit.lead.amount : t("reader.scrubber_member");
        const more = hit.items.length > 1 ? ` ${t("reader.scrubber_more", { n: hit.items.length - 1 })}` : "";
        setHover({
          pct: (hit.x / Math.max(1, rect.width)) * 100,
          text: `${prefix} · ${hit.lead.author}${more}`,
          markerSeq: hit.lead.seq,
        });
        return;
      }

      const hoverTime = xToTime(localX);
      const delta = Math.max(0, effectiveNewest - hoverTime);
      const timeLabel = formatTickLabel(delta, t("reader.live"), frozen);
      const rateVal = formatRateValue(findBucketRate(hoverTime));
      setHover({
        pct,
        text: t("reader.scrubber_tip", { t: timeLabel, n: rateVal }),
        markerSeq: null,
      });
    },
    [hasRange, findHitCluster, xToTime, effectiveNewest, frozen, findBucketRate, t],
  );

  const handlePointerDown = (e: PointerEvent<HTMLDivElement>): void => {
    if (!hasRange || e.button !== 0) return;
    const el = trackRef.current;
    if (!el) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const rect = el.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    draggingRef.current = true;
    dragMovedRef.current = false;
    downXRef.current = localX;

    const hit = findHitCluster(localX, e.clientY - rect.top);
    if (hit) {
      onSeek(hit.items[0]?.t ?? hit.lead.t);
    } else {
      onSeek(xToTime(localX));
    }
    updateHover(e.clientX, e.clientY);
  };

  const handlePointerMove = (e: PointerEvent<HTMLDivElement>): void => {
    if (!hasRange) return;
    updateHover(e.clientX, e.clientY);
    if (!draggingRef.current) return;
    const el = trackRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    if (Math.abs(localX - downXRef.current) > 4) {
      dragMovedRef.current = true;
    }
    if (dragMovedRef.current) {
      onSeek(xToTime(localX));
    }
  };

  const handlePointerUp = (e: PointerEvent<HTMLDivElement>): void => {
    if (draggingRef.current) {
      draggingRef.current = false;
      try {
        e.currentTarget.releasePointerCapture(e.pointerId);
      } catch {
        // Ignore if capture was already released.
      }
    }
  };

  const handlePointerLeave = (): void => {
    if (!draggingRef.current) {
      setHover(null);
    }
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (!hasRange) return;
    const stepMs = e.shiftKey ? 30_000 : 10_000;
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      e.stopPropagation();
      onSeek(clampedPlayhead - stepMs);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      e.stopPropagation();
      onSeek(clampedPlayhead + stepMs);
    } else if (e.key === "Home") {
      e.preventDefault();
      e.stopPropagation();
      onSeek(effectiveOldest);
    } else if (e.key === "End") {
      e.preventDefault();
      e.stopPropagation();
      if (!frozen) onGoLive();
      else onSeek(effectiveNewest);
    }
  };

  const ariaMax = Math.round(spanMs / 1000);
  const ariaNow = hasRange ? Math.round((clampedPlayhead - effectiveOldest) / 1000) : ariaMax;

  return (
    <div
      ref={trackRef}
      className="track"
      id="track"
      role="slider"
      tabIndex={0}
      aria-label={t("reader.scrubber_aria")}
      aria-valuemin={0}
      aria-valuemax={ariaMax}
      aria-valuenow={ariaNow}
      aria-valuetext={headLabel}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerUp}
      onPointerLeave={handlePointerLeave}
      onKeyDown={handleKeyDown}
    >
      <canvas ref={canvasRef} id="cv" />
      <span
        className={`head-tag${isLive && !frozen ? " live" : ""}`}
        id="head-tag"
        style={{ left: `${headPct}%` }}
      >
        {headLabel}
      </span>
      <span
        className="tip"
        id="tip"
        hidden={!hover}
        style={{ left: `clamp(min(90px, 50%), ${hover?.pct ?? 50}%, max(50%, 100% - 90px))` }}
      >
        {hover?.text ?? ""}
      </span>
    </div>
  );
};
