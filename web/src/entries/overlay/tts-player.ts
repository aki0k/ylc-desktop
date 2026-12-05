import type { TtsCue } from "@/types/api";

export interface TtsPlayerOptions {
  enabled?: boolean;
  volume?: number;
  rate?: number;
  onSpeaking: (eventId: string, speaking: boolean) => void;
}

interface ActiveClip {
  cue: TtsCue;
  generation: number;
  settled: boolean;
}

const clampVolume = (value: number): number => {
  if (!Number.isFinite(value)) return 1;
  return Math.min(1, Math.max(0, value));
};

const clampRate = (value: number): number => {
  if (!Number.isFinite(value)) return 1;
  return Math.min(1.5, Math.max(0.7, value));
};

export class TtsPlayer {
  private readonly audio: HTMLAudioElement;
  private readonly onSpeaking: (eventId: string, speaking: boolean) => void;
  private enabled: boolean;
  private playbackRate: number;
  private queue: TtsCue[] = [];
  private active: ActiveClip | null = null;
  private generation = 0;
  private disposed = false;

  constructor(options: TtsPlayerOptions) {
    this.enabled = options.enabled ?? true;
    this.playbackRate = clampRate(options.rate ?? 1);
    this.onSpeaking = options.onSpeaking;
    this.audio = document.createElement("audio");
    this.audio.preload = "auto";
    this.audio.volume = clampVolume(options.volume ?? 1);
    this.audio.playbackRate = this.playbackRate;
    this.audio.addEventListener("ended", this.handleEnded);
    this.audio.addEventListener("error", this.handleError);
  }

  setEnabled = (enabled: boolean): void => {
    this.enabled = enabled;
    if (!enabled) {
      this.reset();
    }
  };

  setVolume = (volume: number): void => {
    this.audio.volume = clampVolume(volume);
  };

  setRate = (rate: number): void => {
    this.playbackRate = clampRate(rate);
    this.audio.playbackRate = this.playbackRate;
  };

  enqueue = (cue: TtsCue): void => {
    if (this.disposed || !this.enabled) return;
    if (this.active?.cue.id === cue.id) return;
    if (this.queue.some((item) => item.id === cue.id)) return;

    this.queue.push(cue);
    if (!this.active) {
      this.pump();
    }
  };

  reset = (): void => {
    this.generation += 1;
    this.queue = [];
    const current = this.active;
    this.active = null;

    this.audio.pause();
    this.audio.removeAttribute("src");
    try {
      this.audio.load();
    } catch {
      // Ignore media reload errors in headless/stub environments.
    }

    if (current && !current.settled) {
      current.settled = true;
      this.onSpeaking(current.cue.event_id, false);
    }
  };

  dispose = (): void => {
    if (this.disposed) return;
    this.disposed = true;
    this.reset();
    this.audio.removeEventListener("ended", this.handleEnded);
    this.audio.removeEventListener("error", this.handleError);
  };

  private pump = (): void => {
    if (this.disposed || !this.enabled || this.active) return;
    const next = this.queue.shift();
    if (!next) return;

    const clip: ActiveClip = {
      cue: next,
      generation: this.generation,
      settled: false,
    };
    this.active = clip;
    this.onSpeaking(next.event_id, true);

    this.audio.src = next.url;
    this.audio.playbackRate = this.playbackRate;
    const playPromise = this.audio.play();
    if (playPromise && typeof playPromise.catch === "function") {
      void playPromise.catch(() => {
        this.finishClip(clip);
      });
    }
  };

  private handleEnded = (): void => {
    if (this.active) {
      this.finishClip(this.active);
    }
  };

  private handleError = (): void => {
    if (this.active) {
      this.finishClip(this.active);
    }
  };

  private finishClip = (clip: ActiveClip): void => {
    if (clip.settled) return;
    clip.settled = true;

    const isCurrent = this.active === clip && clip.generation === this.generation;
    if (isCurrent) {
      this.active = null;
      this.onSpeaking(clip.cue.event_id, false);
    }

    this.ackDone(clip.cue.id);

    if (isCurrent && !this.disposed && this.enabled) {
      this.pump();
    }
  };

  private ackDone = (clipId: string): void => {
    void fetch(`/api/tts/${encodeURIComponent(clipId)}/done`, {
      method: "POST",
    }).catch(() => {
      // Best-effort acknowledgement when server is shutting down or unreachable.
    });
  };
}
