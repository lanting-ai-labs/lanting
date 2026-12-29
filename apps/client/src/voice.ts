import { AudioPlayer } from "nsh";
import { Speech } from "nsh-extra";
import type { SpeechSession } from "nsh-extra";

import { synthesizeSpeech } from "./api";
import { drainSpeechChunks, speakableText, voiceErrorMessage } from "./voice-text";

export {
  drainSpeechChunks,
  mergeDictation,
  speakableText,
  voiceErrorMessage,
} from "./voice-text";

/** Whether on-device speech recognition is available on this platform. */
export async function speechAvailable(): Promise<boolean> {
  try {
    return await Speech.available();
  } catch {
    return false;
  }
}

export interface DictationHandlers {
  /** The microphone is on and the recognizer listens. */
  onStart?: () => void;
  /** The transcript so far; `isFinal` marks the last result of the session. */
  onTranscript?: (text: string, isFinal: boolean) => void;
  /** The session ended; `error` is a human-readable message when it failed. */
  onEnd?: (text: string, error: string | null) => void;
}

export interface Dictation {
  /** Asks the recognizer to finish and emit its final result. */
  stop: () => void;
  /** Ends the session at once and drops the pending result. */
  abort: () => void;
  /** Frees the session when the component goes away. */
  dispose: () => void;
}

/**
 * Starts on-device dictation through NSH's `nsh-extra` speech module.
 * `null` asks the platform to use the user's configured language.
 */
export function startDictation(
  handlers: DictationHandlers,
  lang: string | null = null,
): Dictation {
  let session: SpeechSession | null = null;
  let finished = false;
  const finish = (text: string, error: string | null): void => {
    if (finished) return;
    finished = true;
    session = null;
    handlers.onEnd?.(text, error);
  };
  try {
    session = Speech.start({ lang, interim: true });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    finish("", message);
    return { stop: () => {}, abort: () => {}, dispose: () => {} };
  }
  const active = session;
  active.on("start", () => handlers.onStart?.());
  active.on("result", (result) => handlers.onTranscript?.(result.text, result.isFinal));
  active.on("end", (end) => {
    const code = end.error ?? null;
    if (code && code !== "no-speech") finish(end.text, voiceErrorMessage(code));
    else finish(end.text, null);
  });
  return {
    stop: () => {
      if (!finished) active.stop();
    },
    abort: () => {
      if (!finished) active.abort();
    },
    dispose: () => {
      if (!finished) {
        try {
          active.abort();
        } catch {
          // The session may already have ended on its own.
        }
        finished = true;
        session = null;
      }
    },
  };
}

export interface SpeakOptions {
  sessionId?: string | null;
  voice?: string;
  onStart?: () => void;
  onEnd?: () => void;
  onError?: (message: string) => void;
}

/**
 * Plays synthesized speech through NSH's `AudioPlayer`, one clip at a time.
 *
 * `enqueue` appends sentences to a queue so the next TTS request can start
 * while the previous clip is still playing. `stop` cancels both the queue and
 * the clip in flight.
 */
export class SpeechPlayer {
  private player: AudioPlayer | null = null;
  private queue: string[] = [];
  private options: SpeakOptions = {};
  private generation = 0;
  private pumpingGeneration: number | null = null;

  /** Fetches TTS audio and starts a fresh playback queue. */
  async speak(text: string, options: SpeakOptions = {}): Promise<void> {
    this.stop();
    this.enqueue(text, options);
  }

  /** Appends a sentence to the playback queue, starting it when idle. */
  enqueue(text: string, options: SpeakOptions = {}): void {
    const spoken = speakableText(text);
    if (!spoken) return;
    this.options = { ...this.options, ...options };
    this.queue.push(spoken);
    if (this.pumpingGeneration === null) {
      const generation = this.generation;
      this.pumpingGeneration = generation;
      void this.pump(generation);
    }
  }

  /** Whether a clip is loading/playing or sentences are still queued. */
  isActive(): boolean {
    return (
      this.pumpingGeneration !== null ||
      this.queue.length > 0 ||
      this.player !== null
    );
  }

  private async pump(generation: number): Promise<void> {
    try {
      while (generation === this.generation) {
        const next = this.queue.shift();
        if (next === undefined) break;
        const clip = await synthesizeSpeech({
          text: next,
          voice: this.options.voice,
          sessionId: this.options.sessionId,
        });
        if (generation !== this.generation) return;
        await new Promise<void>((resolve, reject) => {
          const player = new AudioPlayer(clip.url);
          this.player = player;
          let settled = false;
          const finish = (error?: Error): void => {
            if (settled) return;
            settled = true;
            if (this.player === player) this.player = null;
            try {
              player.dispose();
            } catch {
              // The player may already have ended and disposed itself.
            }
            if (error) reject(error);
            else resolve();
          };
          player.on("end", () => finish());
          player.on("error", (error) => finish(new Error(error.message || "语音播放失败")));
          this.options.onStart?.();
          void player.play().catch((error) => {
            finish(error instanceof Error ? error : new Error(String(error)));
          });
        });
      }
      if (generation === this.generation) this.options.onEnd?.();
    } catch (error) {
      if (generation === this.generation) {
        this.queue = [];
        const message = error instanceof Error ? error.message : String(error);
        this.options.onError?.(message || "语音播放失败");
      }
    } finally {
      if (this.pumpingGeneration === generation) {
        this.pumpingGeneration = null;
        if (generation === this.generation && this.queue.length > 0) {
          this.pumpingGeneration = generation;
          void this.pump(generation);
        }
      }
    }
  }

  /** Stops the current clip and clears queued sentences. */
  stop(): void {
    this.generation += 1;
    this.pumpingGeneration = null;
    this.queue = [];
    const player = this.player;
    this.player = null;
    if (!player) return;
    try {
      player.pause();
      player.dispose();
    } catch {
      // The player may already have ended and disposed itself.
    }
  }

  dispose(): void {
    this.stop();
  }
}

/**
 * Incrementally converts a streaming assistant reply into TTS playback.
 *
 * Sentences are sent to TTS as soon as they are complete, and `finish` flushes
 * the tail once the run ends. `onEnd` fires only after both the run finished
 * and every queued clip played, so continuous voice mode knows when to listen
 * again.
 */
export class SpeechStream {
  private buffer = "";
  private player = new SpeechPlayer();
  private options: SpeakOptions;
  private finished = false;
  private stopped = false;
  private hadSpeech = false;
  private drained = false;
  private completed = false;

  constructor(options: SpeakOptions = {}) {
    this.options = options;
  }

  /** Feeds one assistant text delta. */
  push(delta: string): void {
    if (this.finished || this.stopped) return;
    this.buffer += delta;
    const { chunks, rest } = drainSpeechChunks(this.buffer, false);
    this.buffer = rest;
    this.enqueue(chunks);
  }

  /** Flushes the tail after the run completed. */
  finish(fallbackText = ""): void {
    if (this.finished || this.stopped) return;
    this.finished = true;
    const { chunks, rest } = drainSpeechChunks(this.buffer, true);
    this.buffer = rest;
    this.enqueue(chunks);
    if (!this.hadSpeech && !this.player.isActive()) {
      const spoken = speakableText(fallbackText);
      if (spoken) this.enqueue([spoken]);
    }
    if (!this.player.isActive()) this.complete();
  }

  /** Cancels playback and drops buffered text (used for barge-in). */
  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.buffer = "";
    this.player.stop();
  }

  dispose(): void {
    this.stop();
    this.player.dispose();
  }

  private enqueue(chunks: string[]): void {
    if (chunks.length === 0) return;
    this.hadSpeech = true;
    this.drained = false;
    for (const chunk of chunks) {
      this.player.enqueue(chunk, {
        sessionId: this.options.sessionId,
        voice: this.options.voice,
        onStart: () => this.options.onStart?.(),
        onEnd: () => {
          this.drained = true;
          if (this.finished) this.complete();
        },
        onError: (message) => {
          this.drained = true;
          this.stopped = true;
          this.player.stop();
          this.options.onError?.(message);
        },
      });
    }
  }

  private complete(): void {
    if (this.stopped || !this.finished || this.completed) return;
    this.completed = true;
    if (!this.drained) {
      this.drained = true;
    }
    this.options.onEnd?.();
  }
}
