import type { ChatEvent, PaidTier } from "@/types/api";

export type CelebratedEvent =
  | Extract<ChatEvent, { kind: "super_chat" }>
  | Extract<ChatEvent, { kind: "super_sticker" }>
  | Extract<ChatEvent, { kind: "membership"; variant: "gift_purchase" }>;

const SPRING_POP_KEYFRAMES: Keyframe[] = [
  { transform: "translateY(18px) scale(.6)", opacity: 0, offset: 0 },
  { transform: "translateY(-4px) scale(1.08)", opacity: 1, offset: 0.45 },
  { transform: "translateY(1px) scale(.97)", offset: 0.7 },
  { transform: "translateY(0) scale(1.01)", offset: 0.86 },
  { transform: "none", opacity: 1, offset: 1 },
];

const TIER_COLORS: Record<PaidTier, { header: string; body: string }> = {
  1: { header: "#1565C0", body: "#1E88E5" },
  2: { header: "#00B8D4", body: "#00E5FF" },
  3: { header: "#00BFA5", body: "#1DE9B6" },
  4: { header: "#FFB300", body: "#FFCA28" },
  5: { header: "#E65100", body: "#F57C00" },
  6: { header: "#C2185B", body: "#E91E63" },
  7: { header: "#D00000", body: "#E62117" },
};

const prefersReducedMotion = (): boolean =>
  typeof window !== "undefined" &&
  typeof window.matchMedia === "function" &&
  window.matchMedia("(prefers-reduced-motion: reduce)").matches;

export interface CelebrationEngineOptions {
  enabled?: boolean;
  getConfettiLayer: () => HTMLElement | null;
}

export class CelebrationEngine {
  private enabled: boolean;
  private readonly getConfettiLayer: () => HTMLElement | null;
  private readonly pendingTimers = new Set<number>();
  private readonly activeRafs = new Set<number>();
  private readonly activeLayers = new Set<HTMLElement>();

  constructor(options: CelebrationEngineOptions) {
    this.enabled = options.enabled ?? true;
    this.getConfettiLayer = options.getConfettiLayer;
  }

  static isCelebrated = (event: ChatEvent): event is CelebratedEvent =>
    event.kind === "super_chat" ||
    event.kind === "super_sticker" ||
    (event.kind === "membership" && event.variant === "gift_purchase");

  setEnabled = (enabled: boolean): void => {
    this.enabled = enabled;
  };

  play = (node: HTMLElement, event: ChatEvent): void => {
    if (!this.enabled || prefersReducedMotion()) return;
    if (!CelebrationEngine.isCelebrated(event)) return;

    const bubble = node.querySelector<HTMLElement>(".b-bubble");
    if (!bubble) return;

    const tier: number =
      event.kind === "membership" ? 3 : (event.tier ?? 1);

    const palette = this.resolveColors(event);

    node.getAnimations().forEach((anim) => anim.cancel());
    node.animate(SPRING_POP_KEYFRAMES, { duration: 750, easing: "linear" });

    const amountEl = node.querySelector<HTMLElement>(".b-amount, .b-gift-count");
    if (amountEl) {
      this.countUp(amountEl, 700 + tier * 120);
    }

    const host = this.getConfettiLayer();
    if (host) {
      const hr = host.getBoundingClientRect();
      const br = bubble.getBoundingClientRect();
      const hostScale = host.offsetWidth > 0 ? hr.width / host.offsetWidth : 1;
      const safeScale = Number.isFinite(hostScale) && hostScale > 0 ? hostScale : 1;
      const bubbleZoom = bubble.offsetWidth > 0 ? br.width / bubble.offsetWidth : 1;
      const origin = {
        x: (br.left - hr.left) / safeScale + (70 * bubbleZoom) / safeScale,
        y: (br.top - hr.top) / safeScale + 20,
      };
      const count = 10 + tier * 5;
      const timerId = window.setTimeout(() => {
        this.pendingTimers.delete(timerId);
        if (!host.isConnected) return;
        this.spawnConfetti(host, origin, palette, count);
      }, 180);
      this.pendingTimers.add(timerId);
    }

    this.spawnShine(bubble);

    if (tier >= 5) {
      const ringColor =
        event.kind === "membership"
          ? "#FFD84D"
          : (event.colors.body ?? TIER_COLORS[event.tier ?? 5].body);
      this.spawnRing(bubble, ringColor);
    }
  };

  clear = (): void => {
    for (const timerId of this.pendingTimers) {
      window.clearTimeout(timerId);
    }
    this.pendingTimers.clear();

    for (const rafId of this.activeRafs) {
      window.cancelAnimationFrame(rafId);
    }
    this.activeRafs.clear();

    for (const layer of this.activeLayers) {
      layer.remove();
    }
    this.activeLayers.clear();
  };

  dispose = (): void => {
    this.clear();
  };

  private resolveColors = (event: CelebratedEvent): string[] => {
    if (event.kind === "membership") {
      return ["#12A150", "#24C26A", "#FFFFFF", "#FFD84D"];
    }
    const fallback = TIER_COLORS[event.tier ?? 1];
    return [
      event.colors.body ?? fallback.body,
      event.colors.header ?? fallback.header,
      "#FFFFFF",
      "#FFD84D",
    ];
  };

  private countUp = (el: HTMLElement, duration: number): void => {
    const src = el.textContent ?? "";
    const match = src.match(/^(\D*)([\d.,\s]+)(\D*)$/);
    if (!match) return;

    const pre = match[1] ?? "";
    const num = match[2] ?? "";
    const post = match[3] ?? "";

    const sep = /\d[.]\d{3}/.test(num) ? "." : /\d[,]\d{3}/.test(num) ? "," : "";
    const decMatch = sep === "." ? num.match(/,(\d+)$/) : num.match(/\.(\d+)$/);
    const decimals = decMatch?.[1]?.length ?? 0;

    const normalized = num
      .replace(/\s/g, "")
      .replace(sep === "." ? /\./g : /,/g, "")
      .replace(",", ".");
    const value = Number(normalized);
    if (!Number.isFinite(value) || value === 0) return;

    const format = (v: number): string => {
      const fixed = v.toFixed(decimals);
      const [intPart = "0", decPart] = fixed.split(".");
      const grouped = sep ? intPart.replace(/\B(?=(\d{3})+(?!\d))/g, sep) : intPart;
      const decSuffix = decPart ? `${sep === "." ? "," : "."}${decPart}` : "";
      return `${pre}${grouped}${decSuffix}${post}`;
    };

    const start = performance.now();
    el.style.fontVariantNumeric = "tabular-nums";

    let rafId = 0;
    const step = (now: number): void => {
      this.activeRafs.delete(rafId);
      if (!el.isConnected) return;
      const progress = Math.min(1, (now - start) / duration);
      const eased = 1 - Math.pow(1 - progress, 3);
      if (progress < 1) {
        el.textContent = format(value * eased);
        rafId = window.requestAnimationFrame(step);
        this.activeRafs.add(rafId);
      } else {
        el.textContent = src;
      }
    };

    rafId = window.requestAnimationFrame(step);
    this.activeRafs.add(rafId);
  };

  private spawnConfetti = (
    host: HTMLElement,
    origin: { x: number; y: number },
    colors: string[],
    count: number,
  ): void => {
    const layer = document.createElement("div");
    Object.assign(layer.style, {
      position: "absolute",
      left: `${origin.x}px`,
      top: `${origin.y}px`,
      width: "0px",
      height: "0px",
      pointerEvents: "none",
      zIndex: "5",
    });
    host.append(layer);
    this.activeLayers.add(layer);

    const anims: Animation[] = [];
    for (let i = 0; i < count; i++) {
      const particle = document.createElement("i");
      const size = 14 + Math.random() * 12;
      const round = Math.random() < 0.45;
      const color = colors[i % colors.length] ?? "#FFD84D";

      Object.assign(particle.style, {
        position: "absolute",
        width: `${size}px`,
        height: `${round ? size : size * 0.55}px`,
        borderRadius: round ? "50%" : "3px",
        background: color,
        boxShadow: "0 0 0 2px rgba(27,21,48,.45)",
        left: "0px",
        top: "0px",
      });
      layer.append(particle);

      const angle = ((-160 + Math.random() * 140) * Math.PI) / 180;
      const dist = 160 + Math.random() * 240;
      const dx = Math.cos(angle) * dist;
      const dy = Math.sin(angle) * dist;
      const spin = (Math.random() < 0.5 ? -1 : 1) * (240 + Math.random() * 360);

      anims.push(
        particle.animate(
          [
            { transform: "translate(0,0) rotate(0deg) scale(.4)", opacity: 1 },
            {
              transform: `translate(${dx * 0.75}px, ${dy * 0.75}px) rotate(${spin * 0.5}deg) scale(1)`,
              opacity: 1,
              offset: 0.45,
            },
            {
              transform: `translate(${dx}px, ${dy + 220}px) rotate(${spin}deg) scale(.9)`,
              opacity: 0,
            },
          ],
          {
            duration: 1500 + Math.random() * 700,
            easing: "cubic-bezier(.15,.7,.35,1)",
            fill: "forwards",
          },
        ),
      );
    }

    void Promise.allSettled(anims.map((a) => a.finished)).then(() => {
      this.activeLayers.delete(layer);
      layer.remove();
    });
  };

  private spawnShine = (bubble: HTMLElement): void => {
    const wrapper = document.createElement("span");
    Object.assign(wrapper.style, {
      position: "absolute",
      inset: "0",
      borderRadius: "inherit",
      pointerEvents: "none",
      overflow: "hidden",
    });

    const band = document.createElement("span");
    Object.assign(band.style, {
      position: "absolute",
      top: "-20%",
      bottom: "-20%",
      width: "40%",
      left: "-50%",
      background:
        "linear-gradient(100deg, transparent, rgba(255,255,255,.55), transparent)",
      transform: "skewX(-18deg)",
    });

    wrapper.append(band);
    bubble.append(wrapper);

    void band
      .animate([{ left: "-50%" }, { left: "120%" }], {
        duration: 900,
        delay: 350,
        easing: "cubic-bezier(.3,.6,.3,1)",
      })
      .finished.catch(() => undefined)
      .then(() => wrapper.remove());
  };

  private spawnRing = (bubble: HTMLElement, color: string): void => {
    const ring = document.createElement("span");
    Object.assign(ring.style, {
      position: "absolute",
      inset: "-4px",
      borderRadius: "inherit",
      border: `4px solid ${color}`,
      pointerEvents: "none",
    });
    bubble.append(ring);

    void ring
      .animate(
        [
          { transform: "scale(1)", opacity: 0.9 },
          { transform: "scale(1.12)", opacity: 0 },
        ],
        {
          duration: 900,
          iterations: 2,
          easing: "ease-out",
        },
      )
      .finished.catch(() => undefined)
      .then(() => ring.remove());
  };
}
